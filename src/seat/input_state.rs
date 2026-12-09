//! Synchronous platform-free input state validator (`InputState`).
//!
//! Runs inside the control reader **before** forwarding any event to the backend input
//! thread, refusing protocol state violations atomically without mutating state.

use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, Key, KeyState, KeyboardEnter, Lock, PointerFrame, Scroll, ScrollPhase,
    TextCommit, TextDelete,
};
use std::collections::HashSet;

/// Why a syntactically valid protocol input message violates session input state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputRefused(pub &'static str);

impl InputRefused {
    pub const fn detail(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Display for InputRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

const fn button_bit(button: Button) -> u8 {
    match button {
        Button::Primary => 1 << 0,
        Button::Secondary => 1 << 1,
        Button::Tertiary => 1 << 2,
        Button::Back => 1 << 3,
        Button::Forward => 1 << 4,
    }
}

const fn lock_bit(lock: Lock) -> u8 {
    match lock {
        Lock::Caps => 1 << 0,
        Lock::Num => 1 << 1,
    }
}

/// Per-session synchronous model of keyboard focus, held keys, held buttons, locks, and
/// continuous scroll gesture phase.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputState {
    focused: bool,
    held_keys: HashSet<KeyUsage>,
    held_buttons: u8,
    locked: u8,
    scroll_active: bool,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    #[cfg(test)]
    pub fn held_keys(&self) -> &HashSet<KeyUsage> {
        &self.held_keys
    }

    #[cfg(test)]
    pub fn is_button_held(&self, button: Button) -> bool {
        self.held_buttons & button_bit(button) != 0
    }

    #[cfg(test)]
    pub fn is_lock_active(&self, lock: Lock) -> bool {
        self.locked & lock_bit(lock) != 0
    }

    #[cfg(test)]
    pub fn is_scroll_active(&self) -> bool {
        self.scroll_active
    }

    /// Validates and applies `KeyboardEnter`. Refuses if already focused.
    pub fn on_keyboard_enter(&mut self, enter: &KeyboardEnter) -> Result<(), InputRefused> {
        if self.focused {
            return Err(InputRefused("keyboard already entered"));
        }
        self.focused = true;
        self.held_keys.clear();
        self.held_keys.extend(enter.pressed().iter().copied());
        self.locked = enter
            .locked()
            .iter()
            .fold(0u8, |mask, &lock| mask | lock_bit(lock));
        Ok(())
    }

    /// Validates and applies a physical `Key` transition.
    pub fn on_key(&mut self, key: Key) -> Result<(), InputRefused> {
        if !self.focused {
            return Err(InputRefused("key before keyboard_enter"));
        }
        match key.state {
            KeyState::Pressed => {
                if self.held_keys.contains(&key.usage) {
                    return Err(InputRefused("key already held"));
                }
                self.held_keys.insert(key.usage);
            }
            KeyState::Repeated => {
                if !self.held_keys.contains(&key.usage) {
                    return Err(InputRefused("repeat of unheld key"));
                }
            }
            KeyState::Released => {
                if !self.held_keys.remove(&key.usage) {
                    return Err(InputRefused("release of unheld key"));
                }
            }
        }
        Ok(())
    }

    /// Validates all button transitions in `frame` atomically **before** mutating state.
    pub fn on_pointer(&mut self, frame: &PointerFrame) -> Result<(), InputRefused> {
        let mut next_buttons = self.held_buttons;
        for change in frame.buttons() {
            let bit = button_bit(change.button);
            let held = next_buttons & bit != 0;
            match (change.state, held) {
                (ButtonState::Pressed, true) => {
                    return Err(InputRefused("button already held"));
                }
                (ButtonState::Pressed, false) => next_buttons |= bit,
                (ButtonState::Released, false) => {
                    return Err(InputRefused("release of unheld button"));
                }
                (ButtonState::Released, true) => next_buttons &= !bit,
            }
        }
        self.held_buttons = next_buttons;
        if let Some(Scroll::Continuous(scroll)) = frame.scroll() {
            match scroll.phase() {
                Some(ScrollPhase::Began | ScrollPhase::Changed) => self.scroll_active = true,
                Some(ScrollPhase::Ended | ScrollPhase::Cancelled) => self.scroll_active = false,
                None => {}
            }
        }
        Ok(())
    }

    /// Idempotent focus leave: releases all held keys, buttons, locks, and scroll phase.
    pub fn on_leave(&mut self) {
        self.reset();
    }

    /// Settled text commits are valid in any focus state (bounds verified at wire boundary).
    pub fn on_text_commit(&mut self, _commit: &TextCommit) -> Result<(), InputRefused> {
        Ok(())
    }

    /// Editing deletions are valid in any focus state (bounds verified at wire boundary).
    pub fn on_text_delete(&mut self, _delete: &TextDelete) -> Result<(), InputRefused> {
        Ok(())
    }

    /// Clears all tracked state (matching synchronous backend `ReleaseAll`).
    pub fn reset(&mut self) {
        self.focused = false;
        self.held_keys.clear();
        self.held_buttons = 0;
        self.locked = 0;
        self.scroll_active = false;
    }
}
