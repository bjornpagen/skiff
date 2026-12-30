import Foundation
import SkiffWire
import os

/// Runs a `Session` over `Transport`, `VideoDecoder`, `AudioOutput`, and `Viewer`.
///
/// Translates between framed byte streams and decoded `SkiffWire` messages, prioritizes
/// control-stream events via `Mailbox`, and guarantees `VideoDecoder.configure(codec:)`
/// completes before any frame is handed to `VideoDecoder.decode(_:)`.
public enum Driver {
    private enum ControlStage: String, Sendable {
        case read, write, encode
    }

    private enum Mail: Sendable {
        case controlMessage(Data)
        case controlEnded(ControlStage, String)
        case controlMalformed(ProtocolError)
        case laneConnected(any ByteStream)
        case laneRefused(String)
        case laneUnattached(String)
        case laneMessage(Data)
        case laneEnded(String)
        case laneMalformed(ProtocolError)
        case decoderConfigured
        case decoded(UInt32)
        case decoderLost(UInt32)
        case decoderFailed(String)
        case input(SessionInput)
        case close
    }

    private struct OpenLane {
        let stream: any ByteStream
        let reader: MessageReader
        var progress = FrameProgress.ready

        init(stream: any ByteStream) {
            self.stream = stream
            self.reader = MessageReader(stream: stream)
        }
    }

    private enum DisplaySync {
        case waitingForOpen(DisplayWish?)
        case open(lastSent: DisplayWish?)
    }

    public static func run(
        over transport: any Transport,
        video: any VideoDecoder,
        audio: any AudioOutput,
        viewer: any Viewer,
        initialDisplay: DisplayWish?,
        watch: Bool,
        wantsAudio: Bool,
        inputs: some AsyncSequence<SessionInput, Never> & Sendable
    ) async -> End {
        let began = ContinuousClock.now
        log.notice("session started")
        let mail = Mailbox<Mail>()
        let control = transport.control
        let controlReader = MessageReader(stream: control)

        let cause = await withDiscardingTaskGroup(returning: End.self) { group in
            group.addTask {
                for await input in inputs {
                    mail.put(.input(input), from: .elsewhere)
                }
                mail.put(.close, from: .elsewhere)
            }

            var lane: OpenLane?
            var decoderReady = false
            var displaySync = DisplaySync.waitingForOpen(initialDisplay)
            var display = DisplayTrace.idle

            var session = Session.begin(watch: watch, audio: wantsAudio)
            var actions: [Action] = []
            var readingControl = false

            func startControlRead() {
                guard !readingControl else { return }
                readingControl = true
                group.addTask {
                    switch await controlReader.next() {
                    case .message(let payload): mail.put(.controlMessage(payload), from: .control)
                    case .ended(let how): mail.put(.controlEnded(.read, how), from: .control)
                    case .malformed(let error): mail.put(.controlMalformed(error), from: .control)
                    }
                }
            }

            func startLaneReadIfReady() {
                guard decoderReady, session.readyForLaneFrame, var activeLane = lane,
                    activeLane.progress.beginRead()
                else { return }
                lane = activeLane
                let reader = activeLane.reader
                group.addTask {
                    switch await reader.next() {
                    case .message(let payload): mail.put(.laneMessage(payload), from: .elsewhere)
                    case .ended(let how): mail.put(.laneEnded(how), from: .elsewhere)
                    case .malformed(let error): mail.put(.laneMalformed(error), from: .elsewhere)
                    }
                }
            }

            func finish(_ end: End) async -> End {
                log.notice(
                    "session end \(end.tag.rawValue, privacy: .public) elapsed_ms=\(milliseconds(since: began), privacy: .public)"
                )
                lane?.progress.complete(interrupted: true)
                display.close()
                if let activeLane = lane { await activeLane.stream.close() }
                await control.close()
                group.cancelAll()
                return end
            }

            func writeControl(_ up: Up) async {
                do {
                    let data = try up.encodeFramed()
                    switch up {
                    case .display(let wish):
                        let start = ContinuousClock.now
                        try await control.write(data)
                        display.sent(wish, began: start, decodeInFlight: session.decodeInFlight)
                    case .took:
                        let tracking = lane?.progress.beginAcknowledgment() == true
                        try await control.write(data)
                        if tracking { lane?.progress.complete() }
                        display.acknowledged()
                    default:
                        try await control.write(data)
                    }
                } catch let error as StreamFault {
                    mail.put(.controlEnded(.write, "writing: \(error.why)"), from: .control)
                } catch {
                    mail.put(.controlEnded(.encode, "encoding: \(error)"), from: .control)
                }
            }

            while true {
                // Send initial DisplayWish BEFORE Up.watch / Up.audio so the daemon's very first
                // keyframe is already encoded at the viewer's requested resolution and scale.
                if case .waitingForOpen(let pending) = displaySync,
                    actions.contains(where: {
                        if case .opened = $0 { return true }
                        return false
                    })
                {
                    displaySync = .open(lastSent: pending)
                    if let wish = pending {
                        await writeControl(.display(wish))
                    }
                }
                for action in actions {
                    switch action {
                    case .opened(let open):
                        log.notice("session opened")
                        group.addTask {
                            do throws(DecoderFault) {
                                try await video.configure(codec: open.codec)
                                mail.put(.decoderConfigured, from: .elsewhere)
                            } catch {
                                mail.put(.decoderFailed(error.why), from: .elsewhere)
                            }
                        }
                        await viewer.opened(open)

                    case .connectLane:
                        log.notice("lane opening")
                        if let old = lane {
                            await old.stream.close()
                            lane = nil
                        }
                        group.addTask {
                            do throws(StreamFault) {
                                mail.put(.laneConnected(try await transport.openLane()), from: .elsewhere)
                            } catch {
                                mail.put(.laneRefused(error.why), from: .elsewhere)
                            }
                        }

                    case .attachLane(let opening):
                        guard let activeLane = lane else {
                            mail.put(.laneUnattached("no lane is open"), from: .elsewhere)
                            continue
                        }
                        do {
                            try await activeLane.stream.write(try opening.encodeFramed())
                        } catch let error as StreamFault {
                            mail.put(.laneUnattached(error.why), from: .elsewhere)
                        } catch {
                            mail.put(.laneUnattached("\(error)"), from: .elsewhere)
                        }

                    case .send(let up):
                        await writeControl(up)

                    case .decode(let frame):
                        lane?.progress = .decoding(frame.version, .now)
                        display.handing(frame)
                        group.addTask {
                            do throws(DecoderFault) {
                                switch try await video.decode(frame) {
                                case .shown: mail.put(.decoded(frame.version), from: .elsewhere)
                                case .lost: mail.put(.decoderLost(frame.version), from: .elsewhere)
                                }
                            } catch {
                                mail.put(.decoderFailed(error.why), from: .elsewhere)
                            }
                        }

                    case .play(let packet): await audio.play(packet)
                    case .audioStatus(let status): await viewer.audioStatus(status)
                    case .micStatus(let status): await viewer.micStatus(status)
                    case .cursor(let cursor): await viewer.cursor(cursor)
                    case .selection(let selection): await viewer.selection(selection)
                    case .openTarget(let target): await viewer.openTarget(target)
                    case .end(let end): return await finish(end)
                    }
                }

                startControlRead()
                startLaneReadIfReady()

                switch await mail.take() {
                case .controlMessage(let payload):
                    readingControl = false
                    let down: Down
                    do throws(ProtocolError) { down = try Down.decode(payload) } catch {
                        return await finish(.controlMalformed(error))
                    }
                    if case .laneAttached = down { log.notice("lane attached") }
                    actions = session.handle(.down(down))

                case .controlEnded(let stage, let how):
                    log.notice("control ended \(stage.rawValue, privacy: .public)")
                    readingControl = false
                    actions = session.handle(.controlEnded(how))

                case .controlMalformed(let error):
                    readingControl = false
                    return await finish(.controlMalformed(error))

                case .laneConnected(let stream):
                    if let old = lane { await old.stream.close() }
                    lane = OpenLane(stream: stream)
                    actions = session.handle(.laneConnected)

                case .laneRefused(let why): actions = session.handle(.laneRefused(why))
                case .laneUnattached(let why): actions = session.handle(.laneUnattached(why))

                case .laneMessage(let payload):
                    lane?.progress.complete()
                    let frame: Frame
                    do throws(ProtocolError) { frame = try Frame.decode(payload) } catch {
                        return await finish(.laneMalformed(error))
                    }
                    actions = session.handle(.frame(frame))

                case .laneEnded(let how):
                    log.notice("lane ended")
                    lane?.progress.complete(interrupted: true)
                    actions = session.handle(.laneEnded(how))

                case .laneMalformed(let error):
                    lane?.progress.complete(interrupted: true)
                    return await finish(.laneMalformed(error))

                case .decoderConfigured:
                    decoderReady = true
                    actions = []

                case .decoded(let version):
                    lane?.progress.didDecode(version)
                    actions = session.handle(.decoded(version))
                    display.decoded(actions: actions)
                case .decoderLost(let version):
                    lane?.progress.didDecode(version)
                    log.notice("decoder lost")
                    display.lost()
                    actions = session.handle(.decoderLost(version))
                case .decoderFailed(let why): actions = session.handle(.decoderFailed(why))

                case .input(let input):
                    switch input {
                    case .say(let up):
                        actions = session.handle(.say(up))
                    case .display(let wish):
                        switch displaySync {
                        case .waitingForOpen:
                            displaySync = .waitingForOpen(wish)
                            actions = []
                        case .open(let lastSent):
                            if wish != lastSent {
                                displaySync = .open(lastSent: wish)
                                actions = session.handle(.say(.display(wish)))
                            } else {
                                actions = []
                            }
                        }
                    case .wantsVideo(let on): actions = session.handle(.wantsVideo(on))
                    case .wantsAudio(let on): actions = session.handle(.wantsAudio(on))
                    }

                case .close:
                    actions = session.handle(.close)
                }
            }
        }

        for case .laneConnected(let stream) in mail.left() { await stream.close() }
        return cause
    }
}
