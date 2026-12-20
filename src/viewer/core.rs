//! Shared client session policy. The host owns payloads and I/O. No capability,
//! frame, address, packet or user data crosses the decision boundary.
//!
//! The native entry point and the browser table use the same typed transition.
//! Neither is a wire format. The schema and socket protocols remain independent.

macro_rules! labels {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Copy, Clone, Debug, Eq, PartialEq)]
        #[repr(u8)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    }
}

labels!(Phase {
    Waiting,
    Opening,
    Unconfirmed,
    Ready,
    UnconfirmedBusy,
    Busy,
    Draining,
    Ended,
});

// Values which refer to payload data are classified at the host boundary.
// A completion with a different frame version is stale, even across a lane loss.
labels!(Signal {
    Open,
    WrongSchema,
    Confirm,
    Down,
    EndedByPeer,
    Connected,
    Refused,
    Unattached,
    LaneEnded,
    Key,
    Delta,
    Decoded,
    Lost,
    Stale,
    Say,
    VideoChanged,
    AudioChanged,
    Stop,
});

labels!(Expectation {
    First,
    Resync,
    Through
});

// Ordered effects. The adapter supplies the original payload or version.
// All acknowledgements precede any watch reset and replacement lane.
labels!(Effect {
    Ignore,
    Begin,
    Forward,
    End,
    Mismatch,
    BeforeOpen,
    DuplicateOpen,
    BadConfirmation,
    Attach,
    Connect,
    Decode,
    Take,
    TakeConnect,
    Lost,
    LostConnect,
    EarlyDelta,
    BeforeLane,
    NoLane,
    Overlap,
    SetVideo,
    SetAudio,
    SetVideoSend,
    SetAudioSend,
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub phase: Phase,
    pub expectation: Expectation,
    pub effect: Effect,
}

// A transition carries up to four ordered payload operations, low nibble first.
// Zero ends the sequence. Only the host knows the user's video and audio wishes.
labels!(Command {
    Done,
    Connect,
    Attach,
    Decode,
    Take,
    Watch,
    Audio,
    IfWatching,
    IfListening,
    Opened,
    Forward,
});

const _: () = {
    assert!(Phase::ALL.len() <= 16);
    assert!(Expectation::ALL.len() <= 16);
    assert!(Effect::ALL.len() <= 256);
    assert!(Command::ALL.len() <= 16);
};

impl Effect {
    fn commands(self) -> [Command; 4] {
        use Command as C;
        let z = C::Done;
        match self {
            Self::Begin => [C::Connect, C::IfWatching, C::IfListening, C::Opened],
            Self::Forward => [C::Forward, z, z, z],
            Self::Attach => [C::Attach, z, z, z],
            Self::Connect => [C::Connect, z, z, z],
            Self::Decode => [C::Decode, z, z, z],
            Self::Take => [C::Take, z, z, z],
            Self::Lost => [C::Take, C::IfWatching, z, z],
            Self::TakeConnect => [C::Take, C::Connect, z, z],
            Self::LostConnect => [C::Take, C::IfWatching, C::Connect, z],
            Self::SetVideoSend => [C::Watch, z, z, z],
            Self::SetAudioSend => [C::Audio, z, z, z],
            Self::Ignore
            | Self::End
            | Self::Mismatch
            | Self::BeforeOpen
            | Self::DuplicateOpen
            | Self::BadConfirmation
            | Self::EarlyDelta
            | Self::BeforeLane
            | Self::NoLane
            | Self::Overlap
            | Self::SetVideo
            | Self::SetAudio => [z; 4],
        }
    }
}

impl Step {
    pub fn packed(self) -> u32 {
        let [a, b, c, d] = self.effect.commands();
        u32::from(self.phase as u8)
            | (u32::from(self.expectation as u8) << 4)
            | (u32::from(self.effect as u8) << 8)
            | (u32::from(a as u8) << 16)
            | (u32::from(b as u8) << 20)
            | (u32::from(c as u8) << 24)
            | (u32::from(d as u8) << 28)
    }
}

/// The web relay diagnoses out-of-order frames. The native reader can receive
/// an already-queued read after cancellation and drops it. The web viewer
/// resets resync on connection, the native viewer at replacement request.
pub fn step(phase: Phase, expectation: Expectation, signal: Signal, web: bool) -> Step {
    use Effect as E;
    use Expectation::{First, Resync, Through};
    use Phase::*;
    use Signal::*;

    let go = |phase, expectation, effect| Step {
        phase,
        expectation,
        effect,
    };
    let stay = |effect| go(phase, expectation, effect);
    let end = |effect| go(Ended, First, effect);
    let idle = stay(E::Ignore);
    if phase == Ended {
        return idle;
    }

    match signal {
        Stop => end(E::End),
        Stale => idle,
        VideoChanged => stay(if phase == Waiting {
            E::SetVideo
        } else {
            E::SetVideoSend
        }),
        AudioChanged => stay(if phase == Waiting {
            E::SetAudio
        } else {
            E::SetAudioSend
        }),
        Open | WrongSchema => {
            if phase != Waiting {
                end(E::DuplicateOpen)
            } else if signal == WrongSchema {
                end(E::Mismatch)
            } else {
                go(Opening, First, E::Begin)
            }
        }
        Confirm | Down | EndedByPeer if phase == Waiting => end(E::BeforeOpen),
        EndedByPeer => end(E::End),
        Confirm => match phase {
            Unconfirmed => go(Ready, expectation, E::Ignore),
            UnconfirmedBusy => go(Busy, expectation, E::Ignore),
            Waiting | Opening | Ready | Busy | Draining | Ended => end(E::BadConfirmation),
        },
        Say if phase == Waiting => idle,
        Say | Down => stay(E::Forward),
        Connected if phase == Opening => {
            let fresh = if expectation == Resync {
                First
            } else {
                expectation
            };
            go(Unconfirmed, fresh, E::Attach)
        }
        Refused if phase == Opening => end(E::End),
        Unattached if matches!(phase, Unconfirmed | UnconfirmedBusy | Ready | Busy) => end(E::End),
        Connected | Refused | Unattached => idle,
        LaneEnded => match phase {
            Waiting | Opening | Draining | Ended => idle,
            Unconfirmed | UnconfirmedBusy => end(E::End),
            Ready => go(
                Opening,
                if !web && expectation == Resync {
                    First
                } else {
                    expectation
                },
                E::Connect,
            ),
            Busy => go(Draining, expectation, E::Ignore),
        },
        Key | Delta => match phase {
            Unconfirmed | Ready => match (signal == Delta, expectation) {
                (true, First) => end(E::EarlyDelta),
                (true, Resync) => stay(E::Take),
                (false, _) | (true, Through) => go(
                    if phase == Ready {
                        Busy
                    } else {
                        UnconfirmedBusy
                    },
                    expectation,
                    E::Decode,
                ),
            },
            Waiting if web => end(E::BeforeLane),
            Opening | Draining if web => end(E::NoLane),
            UnconfirmedBusy | Busy if web => end(E::Overlap),
            Waiting | Opening | Draining | UnconfirmedBusy | Busy | Ended => idle,
        },
        Decoded | Lost => {
            let lost = signal == Lost;
            match phase {
                Draining => go(
                    Opening,
                    if !lost {
                        Through
                    } else if web {
                        Resync
                    } else {
                        First
                    },
                    if lost { E::LostConnect } else { E::TakeConnect },
                ),
                UnconfirmedBusy | Busy => go(
                    if phase == Busy { Ready } else { Unconfirmed },
                    if lost { Resync } else { Through },
                    if lost { E::Lost } else { E::Take },
                ),
                Waiting | Opening | Ready | Unconfirmed | Ended => idle,
            }
        }
    }
}

/// Scalar, allocation-free C ABI for Apple. Invalid tags fail closed.
/// This only crosses the library boundary, never the network.
#[no_mangle]
pub extern "C" fn skiff_viewer_step_v1(phase: u32, expectation: u32, signal: u32) -> u32 {
    let (Some(&phase), Some(&expectation), Some(&signal)) = (
        Phase::ALL.get(phase as usize),
        Expectation::ALL.get(expectation as usize),
        Signal::ALL.get(signal as usize),
    ) else {
        return u32::MAX;
    };
    step(phase, expectation, signal, false).packed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_loss_drains_and_takes_before_reopening() {
        use Expectation::*;
        use Phase::*;
        use Signal::*;
        assert_eq!(
            Effect::LostConnect.commands(),
            [
                Command::Take,
                Command::IfWatching,
                Command::Connect,
                Command::Done
            ]
        );
        let lost = step(Busy, Through, LaneEnded, false);
        assert_eq!(lost.phase, Draining);
        assert_eq!(step(Draining, Through, Stale, false), lost);
        assert_eq!(
            step(Draining, Through, Decoded, false),
            Step {
                phase: Opening,
                expectation: Through,
                effect: Effect::TakeConnect
            }
        );
        assert_eq!(
            step(Draining, Through, Lost, false),
            Step {
                phase: Opening,
                expectation: First,
                effect: Effect::LostConnect
            }
        );
        assert_eq!(
            step(UnconfirmedBusy, Through, LaneEnded, false).phase,
            Ended
        );
    }

    #[test]
    fn terminal_states_never_restart_and_bad_tags_are_rejected() {
        for &s in Signal::ALL {
            for web in [false, true] {
                assert_eq!(
                    step(Phase::Ended, Expectation::First, s, web).effect,
                    Effect::Ignore
                );
            }
        }
        assert_eq!(skiff_viewer_step_v1(0, 0, u32::MAX), u32::MAX);
    }

    #[test]
    fn resync_and_stray_frames_respect_the_transport() {
        use Expectation::*;
        use Phase::*;
        use Signal::*;
        assert_eq!(step(Ready, First, Delta, true).effect, Effect::EarlyDelta);
        assert_eq!(step(Ready, Resync, Delta, false).effect, Effect::Take);
        assert_eq!(step(Busy, Through, Delta, false).effect, Effect::Ignore);
        assert_eq!(step(Busy, Through, Delta, true).effect, Effect::Overlap);
        assert_eq!(step(UnconfirmedBusy, First, Confirm, false).phase, Busy);
    }
}
