import Synchronization

/// What a running session waits for: one thing at a time, taken by the one task that runs it
/// and put by the tasks that read and decode for it.
///
/// What the control stream brought is taken before anything else that is in, as the relay's
/// loop prefers its control stream (`biased` in src/relay/session.rs): a lane's end and the
/// daemon's confirmation of that lane can both be in, and the confirmation is read first.
final class Mailbox<Mail: Sendable>: Sendable {
    private enum State: Sendable {
        /// Nobody waits: what is in, the control stream's and the rest, each in its order.
        case holding(control: [Mail], rest: [Mail])
        /// The session waits, and nothing is in.
        case waiting(CheckedContinuation<Mail, Never>)
    }

    enum From: Sendable {
        case control
        case elsewhere
    }

    /// What a put came to: it is in, or the taker that waited is to be given it.
    private enum Step {
        case held
        case wake(CheckedContinuation<Mail, Never>)
    }

    private let state = Mutex(State.holding(control: [], rest: []))

    func put(_ mail: Mail, from: From) {
        let step: Step = state.withLock { state in
            switch state {
            case .holding(var control, var rest):
                switch from {
                case .control: control.append(mail)
                case .elsewhere: rest.append(mail)
                }
                state = .holding(control: control, rest: rest)
                return .held
            case .waiting(let waiter):
                state = .holding(control: [], rest: [])
                return .wake(waiter)
            }
        }
        switch step {
        case .held: break
        case .wake(let waiter): waiter.resume(returning: mail)
        }
    }

    /// The next thing: the control stream's first. One task takes, one take at a time.
    func take() async -> Mail {
        await withCheckedContinuation { waiter in
            let ready: [Mail] = state.withLock { state in
                guard case .holding(var control, var rest) = state else {
                    preconditionFailure("a mailbox has one taker")
                }
                if control.isEmpty, rest.isEmpty {
                    state = .waiting(waiter)
                    return []
                }
                let mail = control.isEmpty ? rest.removeFirst() : control.removeFirst()
                state = .holding(control: control, rest: rest)
                return [mail]
            }
            for mail in ready { waiter.resume(returning: mail) }
        }
    }

    /// What is in and was never taken, which the mailbox then no longer holds: asked once
    /// nobody takes or puts any more.
    func left() -> [Mail] {
        state.withLock { state in
            switch state {
            case .holding(let control, let rest):
                state = .holding(control: [], rest: [])
                return control + rest
            case .waiting: return []
            }
        }
    }
}
