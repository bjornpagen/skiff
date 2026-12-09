import Foundation
import VoxlWire

/// Runs a `Session` over `Transport`, `VideoDecoder`, `AudioOutput`, and `Viewer`.
///
/// Translates between framed byte streams and decoded `VoxlWire` messages, prioritizes
/// control-stream events via `Mailbox`, and guarantees `VideoDecoder.configure(codec:)`
/// completes before any frame is handed to `VideoDecoder.decode(_:)`.
public enum Driver {
    private enum Mail: Sendable {
        case controlMessage(Data)
        case controlEnded(String)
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

            var currentLane: (any ByteStream)?
            var laneReader: MessageReader?
            var isKeyed = false
            var decoderReady = false
            var pendingDisplay = initialDisplay
            var lastSentDisplay: DisplayWish?
            var pendingOpened: Open?

            var (session, actions) = Session.begin(watch: watch, audio: wantsAudio)
            var readingControl = false
            var readingLane = false

            func startControlRead() {
                guard !readingControl else { return }
                readingControl = true
                group.addTask {
                    switch await controlReader.next() {
                    case .message(let payload): mail.put(.controlMessage(payload), from: .control)
                    case .ended(let how): mail.put(.controlEnded(how), from: .control)
                    case .malformed(let error): mail.put(.controlMalformed(error), from: .control)
                    }
                }
            }

            func startLaneReadIfReady() {
                guard !readingLane, decoderReady, session.readyForLaneFrame, let reader = laneReader
                else { return }
                readingLane = true
                group.addTask {
                    switch await reader.next() {
                    case .message(let payload): mail.put(.laneMessage(payload), from: .elsewhere)
                    case .ended(let how): mail.put(.laneEnded(how), from: .elsewhere)
                    case .malformed(let error): mail.put(.laneMalformed(error), from: .elsewhere)
                    }
                }
            }

            func finish(_ end: End) async -> End {
                if let lane = currentLane { await lane.close() }
                await control.close()
                group.cancelAll()
                return end
            }

            while true {
                for action in actions {
                    switch action {
                    case .connectLane:
                        if let old = currentLane {
                            await old.close()
                            currentLane = nil
                            laneReader = nil
                        }
                        readingLane = false
                        group.addTask {
                            do throws(StreamFault) {
                                mail.put(.laneConnected(try await transport.openLane()), from: .elsewhere)
                            } catch {
                                mail.put(.laneRefused(error.why), from: .elsewhere)
                            }
                        }

                    case .attachLane(let opening):
                        guard let stream = currentLane else {
                            mail.put(.laneUnattached("no lane is open"), from: .elsewhere)
                            continue
                        }
                        do {
                            try await stream.write(try opening.encodeFramed())
                        } catch let error as StreamFault {
                            mail.put(.laneUnattached(error.why), from: .elsewhere)
                        } catch {
                            mail.put(.laneUnattached("\(error)"), from: .elsewhere)
                        }

                    case .send(let up):
                        do {
                            try await control.write(try up.encodeFramed())
                        } catch let error as StreamFault {
                            mail.put(.controlEnded("writing: \(error.why)"), from: .control)
                        } catch {
                            mail.put(.controlEnded("encoding: \(error)"), from: .control)
                        }

                    case .decode(let frame):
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
                    case .link(let link): await viewer.link(link)
                    case .end(let end): return await finish(end)
                    }
                }

                if let open = pendingOpened {
                    pendingOpened = nil
                    await viewer.opened(open)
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
                    actions = session.handle(.down(down))
                    if case .open(let open) = down, !session.ended {
                        isKeyed = true
                        pendingOpened = open
                        if let wish = pendingDisplay, wish != lastSentDisplay {
                            lastSentDisplay = wish
                            actions += session.handle(.say(.display(wish)))
                        }
                        group.addTask {
                            do throws(DecoderFault) {
                                try await video.configure(codec: open.codec)
                                mail.put(.decoderConfigured, from: .elsewhere)
                            } catch {
                                mail.put(.decoderFailed(error.why), from: .elsewhere)
                            }
                        }
                    }

                case .controlEnded(let how):
                    readingControl = false
                    actions = session.handle(.controlEnded(how))

                case .controlMalformed(let error):
                    readingControl = false
                    return await finish(.controlMalformed(error))

                case .laneConnected(let stream):
                    if let old = currentLane { await old.close() }
                    currentLane = stream
                    laneReader = MessageReader(stream: stream)
                    readingLane = false
                    actions = session.handle(.laneConnected)

                case .laneRefused(let why): actions = session.handle(.laneRefused(why))
                case .laneUnattached(let why): actions = session.handle(.laneUnattached(why))

                case .laneMessage(let payload):
                    readingLane = false
                    let frame: Frame
                    do throws(ProtocolError) { frame = try Frame.decode(payload) } catch {
                        return await finish(.laneMalformed(error))
                    }
                    actions = session.handle(.frame(frame))

                case .laneEnded(let how):
                    readingLane = false
                    actions = session.handle(.laneEnded(how))

                case .laneMalformed(let error):
                    readingLane = false
                    return await finish(.laneMalformed(error))

                case .decoderConfigured:
                    decoderReady = true
                    actions = []

                case .decoded(let version): actions = session.handle(.decoded(version))
                case .decoderLost(let version): actions = session.handle(.decoderLost(version))
                case .decoderFailed(let why): actions = session.handle(.decoderFailed(why))

                case .input(let input):
                    switch input {
                    case .say(let up):
                        actions = session.handle(.say(up))
                    case .display(let wish):
                        pendingDisplay = wish
                        if isKeyed, wish != lastSentDisplay {
                            lastSentDisplay = wish
                            actions = session.handle(.say(.display(wish)))
                        } else {
                            actions = []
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
