//! Single-seat daemon core replacing the legacy multi-client hub.
//!
//! At most one session holds the seat at any instant (`Seat::Empty | Seat::Taken`).
//! Joining displaces any prior occupant, flushes `Down::Ended(Displaced)` before closing,
//! cancels the old reader without aborting its writer, and synchronously releases all
//! held inputs and audio before the new session begins.

pub mod desk;
mod desk_media;
pub mod input_state;
pub mod link;
#[allow(clippy::module_inception)]
pub mod seat;
pub mod session;
pub mod sink;
pub mod stats;
#[cfg(test)]
pub(crate) mod tests;
pub mod token;
pub mod viewer;
pub mod wake;

pub use desk::Desk;
pub use desk_media::OpenDelivery;
#[cfg(test)]
pub use input_state::InputRefused;
pub use input_state::InputState;
pub use sink::ControlReceiver;
pub use stats::Stats;
pub use token::SeatToken;
#[cfg(test)]
pub use viewer::Viewer;
pub use viewer::{Audience, Chain, Part};
#[allow(unused_imports)]
pub use wake::{wait_any, wait_slice, Waitable, Wake};
