// A session, run: the state machine (`Session`) over the host's seams. The driver does what
// the session's actions say, in their order, and tells it what came of them; it decides
// nothing itself.
//
// One task runs the session. Beside it run only the waits the session asked for: one read of
// the control stream, one of the lane, the lane's stream being opened, the decoder with its
// one update (and its beginning, with a stream's first), and the viewer's input. Each puts what came of it in the session's mailbox, and
// none is asked again before the session acted on the last: a host that is slow backs up its
// streams, and nothing gathers here.
//
// What the control stream brought is acted on before anything else that is in (`Mailbox`).
// When the session ends, its streams are closed and every wait is cancelled, and the run
// returns once they have ended: nothing of a session outlives its run.

public enum Driver {
    /// What is put in a session's mailbox.
    private enum Mail: Sendable {
        case event(Event)
        /// The lane's stream that was asked for came.
        case lane(any ByteStream)
    }

    /// The lane's stream, as the driver has it.
    private enum Lane {
        /// Asked for, and not here yet.
        case asked
        case open(any ByteStream)
    }

    /// Runs one session to its end, and says why it ended.
    ///
    /// `window` and `wants` are the viewer's as the session begins; `inputs` is what the
    /// viewer does from then on, and its end is the viewer closing the session. Cancelling
    /// the task that runs this ends `inputs` (an `AsyncStream`'s ends so), and so closes
    /// the session too.
    public static func run(
        over transport: any Transport, video: any VideoDecoder, audio: any AudioDecoder,
        viewer: any Viewer, window: WindowSize, wants: Wants,
        inputs: some AsyncSequence<Input, Never> & Sendable
    ) async -> End {
        let mail = Mailbox<Mail>()
        let control = transport.control
        let cause = await withDiscardingTaskGroup(returning: End.self) { group in
            group.addTask {
                for await input in inputs { mail.put(.event(input.event), from: .elsewhere) }
                mail.put(.event(.close), from: .elsewhere)
            }
            var lane = Lane.asked
            var (session, actions) = Session.begin(window: window, wants: wants)
            // The control stream is read from the first, and again once what a read
            // brought was acted on.
            var readControl = true
            while true {
                for action in actions {
                    switch action {
                    case .connect:
                        if case .open(let old) = lane { await old.close() }
                        lane = .asked
                        group.addTask {
                            do throws(StreamFault) {
                                mail.put(.lane(try await transport.openLane()), from: .elsewhere)
                            } catch {
                                mail.put(.event(.laneRefused(error.why)), from: .elsewhere)
                            }
                        }
                    case .attach(let opening):
                        do throws(StreamFault) {
                            switch lane {
                            case .open(let stream): try await stream.write(opening.encoded)
                            case .asked: throw StreamFault("no lane is open")
                            }
                        } catch {
                            mail.put(.event(.laneUnattached(error.why)), from: .elsewhere)
                        }
                    case .read:
                        switch lane {
                        case .open(let stream):
                            group.addTask {
                                switch await stream.read() {
                                case .bytes(let bytes):
                                    mail.put(.event(.lane(bytes)), from: .elsewhere)
                                case .ended(let how):
                                    mail.put(.event(.laneEnded(how)), from: .elsewhere)
                                }
                            }
                        case .asked:
                            mail.put(.event(.laneEnded("no lane is open")), from: .elsewhere)
                        }
                    case .drop:
                        switch lane {
                        case .open(let stream): await stream.close()
                        case .asked: break
                        }
                    case .send(let up):
                        do throws(StreamFault) { try await control.write(up.framed) } catch {
                            mail.put(
                                .event(.controlEnded("writing: \(error.why)")), from: .control)
                        }
                    case .begin(let codec, let update):
                        // The decoder is begun where its first update waits, beside the
                        // session and not in its way.
                        group.addTask {
                            do throws(DecoderFault) {
                                try await video.begin(codec: codec)
                                switch try await video.decode(update) {
                                case .shown: mail.put(.event(.decoded), from: .elsewhere)
                                case .lost:
                                    // A keyframe is coded against nothing: a decoder just
                                    // begun that says otherwise cannot go on.
                                    mail.put(
                                        .event(
                                            .decoderFailed(
                                                "the decoder held nothing to lose at a keyframe")),
                                        from: .elsewhere)
                                }
                            } catch {
                                mail.put(.event(.decoderFailed(error.why)), from: .elsewhere)
                            }
                        }
                    case .decode(let update):
                        group.addTask {
                            do throws(DecoderFault) {
                                switch try await video.decode(update) {
                                case .shown: mail.put(.event(.decoded), from: .elsewhere)
                                case .lost: mail.put(.event(.decoderLost), from: .elsewhere)
                                }
                            } catch {
                                mail.put(.event(.decoderFailed(error.why)), from: .elsewhere)
                            }
                        }
                    case .play(let packet): await audio.play(packet)
                    case .hello(let hello): await viewer.hello(hello)
                    case .cursor(let cursor): await viewer.cursor(cursor)
                    case .clipboard(let clipboard): await viewer.clipboard(clipboard)
                    case .microphone(let on): await viewer.microphone(on: on)
                    case .open(let opened): await viewer.open(opened)
                    case .end(let cause):
                        if case .open(let stream) = lane { await stream.close() }
                        await control.close()
                        group.cancelAll()
                        return cause
                    }
                }
                if readControl {
                    readControl = false
                    group.addTask {
                        switch await control.read() {
                        case .bytes(let bytes):
                            mail.put(.event(.control(bytes)), from: .control)
                        case .ended(let how):
                            mail.put(.event(.controlEnded(how)), from: .control)
                        }
                    }
                }
                let event: Event
                switch await mail.take() {
                case .event(let came): event = came
                case .lane(let stream):
                    lane = .open(stream)
                    event = .laneConnected
                }
                if case .control = event { readControl = true }
                actions = session.handle(event)
            }
        }
        // Every wait is over. A lane's stream that came and was never taken, as one does
        // that was still being opened when the session ended, is closed with the rest.
        for case .lane(let stream) in mail.left() { await stream.close() }
        return cause
    }
}
