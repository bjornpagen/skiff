//! Single-seat invariant: at most one session holds the desktop at any instant.

use super::session::Session;
use super::token::SeatToken;

/// The daemon's one seat: empty, or occupied by one [`Session`].
pub enum Seat {
    Empty,
    Taken(Box<Session>),
}

impl Seat {
    /// Borrows the seated session only if its token matches `token`.
    pub fn matching(&mut self, token: SeatToken) -> Option<&mut Session> {
        match self {
            Seat::Taken(s) if s.token == token => Some(s),
            Seat::Taken(_) | Seat::Empty => None,
        }
    }

    /// Takes the seated session out of the seat only if its token matches `token`.
    pub fn take_matching(&mut self, token: SeatToken) -> Option<Session> {
        match self {
            Seat::Taken(s) if s.token == token => match std::mem::replace(self, Seat::Empty) {
                Seat::Taken(s) => Some(*s),
                Seat::Empty => None,
            },
            Seat::Taken(_) | Seat::Empty => None,
        }
    }
}
