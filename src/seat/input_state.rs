//! Synchronous platform-free input state validator (`InputState`).
//!
//! Runs inside the control reader **before** forwarding any event to the backend input
//! thread, refusing protocol state violations atomically without mutating state.

use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, ContinuousScroll, Deliver, Key, KeyState, KeyboardEnter, Lock,
    PointerEvent, Scroll, ScrollMovePhase, ScrollStop, TabletButton, TabletFrame, TabletGesture,
    TabletPose, TabletTool, TabletUpdate, TextCommit, TextDelete,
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

const fn tablet_button_bit(button: TabletButton) -> u8 {
    match button {
        TabletButton::Stylus => 1 << 0,
        TabletButton::Stylus2 => 1 << 1,
        TabletButton::Stylus3 => 1 << 2,
    }
}

/// Stylus proximity, tip contact, and barrel button state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TabletState {
    #[default]
    OutOfProximity,
    InProximity {
        tool: TabletTool,
        tip_down: bool,
        held_buttons: u8,
    },
}

/// Keyboard focus state: held keys and lock bitmask exist only while focused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum KeyboardFocus {
    #[default]
    Unfocused,
    Focused {
        held_keys: HashSet<KeyUsage>,
        locked: u8,
    },
}

/// Per-session synchronous model of keyboard focus, held keys, held buttons, locks,
/// continuous scroll gesture phase, and stylus proximity/tip/barrel buttons.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputState {
    keyboard: KeyboardFocus,
    held_buttons: u8,
    scroll_active: bool,
    tablet: TabletState,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn is_focused(&self) -> bool {
        matches!(self.keyboard, KeyboardFocus::Focused { .. })
    }

    #[cfg(test)]
    pub fn held_keys(&self) -> HashSet<KeyUsage> {
        match &self.keyboard {
            KeyboardFocus::Unfocused => HashSet::new(),
            KeyboardFocus::Focused { held_keys, .. } => held_keys.clone(),
        }
    }

    #[cfg(test)]
    pub fn is_button_held(&self, button: Button) -> bool {
        self.held_buttons & button_bit(button) != 0
    }

    #[cfg(test)]
    pub fn is_lock_active(&self, lock: Lock) -> bool {
        match self.keyboard {
            KeyboardFocus::Unfocused => false,
            KeyboardFocus::Focused { locked, .. } => locked & lock_bit(lock) != 0,
        }
    }

    #[cfg(test)]
    pub fn is_scroll_active(&self) -> bool {
        self.scroll_active
    }

    #[cfg(test)]
    pub fn is_tablet_in_proximity(&self) -> bool {
        matches!(self.tablet, TabletState::InProximity { .. })
    }

    #[cfg(test)]
    pub fn tablet_tool(&self) -> Option<TabletTool> {
        match self.tablet {
            TabletState::OutOfProximity => None,
            TabletState::InProximity { tool, .. } => Some(tool),
        }
    }

    #[cfg(test)]
    pub fn is_tablet_tip_down(&self) -> bool {
        matches!(self.tablet, TabletState::InProximity { tip_down: true, .. })
    }

    #[cfg(test)]
    pub fn is_tablet_button_held(&self, button: TabletButton) -> bool {
        match self.tablet {
            TabletState::OutOfProximity => false,
            TabletState::InProximity { held_buttons, .. } => {
                held_buttons & tablet_button_bit(button) != 0
            }
        }
    }

    /// Validates and applies `KeyboardEnter`. Refuses if already focused.
    pub fn on_keyboard_enter(&mut self, enter: &KeyboardEnter) -> Result<(), InputRefused> {
        if matches!(self.keyboard, KeyboardFocus::Focused { .. }) {
            return Err(InputRefused("keyboard already entered"));
        }
        let held_keys = enter.pressed().iter().copied().collect();
        let locked = enter
            .locked()
            .iter()
            .fold(0u8, |mask, &lock| mask | lock_bit(lock));
        self.keyboard = KeyboardFocus::Focused { held_keys, locked };
        Ok(())
    }

    /// Validates and applies a physical `Key` transition.
    pub fn on_key(&mut self, key: Key) -> Result<(), InputRefused> {
        let KeyboardFocus::Focused { held_keys, .. } = &mut self.keyboard else {
            return Err(InputRefused("key before keyboard_enter"));
        };
        match key.state {
            KeyState::Pressed => {
                if held_keys.contains(&key.usage) {
                    return Err(InputRefused("key already held"));
                }
                held_keys.insert(key.usage);
            }
            KeyState::Repeated => {
                if !held_keys.contains(&key.usage) {
                    return Err(InputRefused("repeat of unheld key"));
                }
            }
            KeyState::Released => {
                if !held_keys.remove(&key.usage) {
                    return Err(InputRefused("release of unheld key"));
                }
            }
        }
        Ok(())
    }

    /// Validates all button transitions in `event` atomically **before** mutating state.
    pub fn on_pointer(&mut self, event: &PointerEvent) -> Result<(), InputRefused> {
        let mut next_buttons = self.held_buttons;
        for change in event.buttons() {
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
        if let Some(Scroll::Continuous(scroll)) = event.scroll() {
            match scroll {
                ContinuousScroll::Move(mv) => match mv.phase() {
                    Some(ScrollMovePhase::Began | ScrollMovePhase::Changed) => {
                        self.scroll_active = true;
                    }
                    None => {}
                },
                ContinuousScroll::Stop(ScrollStop::Ended | ScrollStop::Cancelled) => {
                    self.scroll_active = false;
                }
            }
        }
        Ok(())
    }

    /// Validates and applies a [`TabletFrame`] transition atomically before mutating state.
    pub fn on_tablet(&mut self, frame: &TabletFrame) -> Result<(), InputRefused> {
        match frame {
            TabletFrame::ProximityIn(prox) => {
                if matches!(self.tablet, TabletState::InProximity { .. }) {
                    return Err(InputRefused("tablet already in proximity"));
                }
                self.tablet = TabletState::InProximity {
                    tool: prox.tool,
                    tip_down: prox.pose.is_contact(),
                    held_buttons: 0,
                };
                Ok(())
            }
            TabletFrame::Update(update) => {
                let TabletState::InProximity {
                    tool,
                    tip_down,
                    held_buttons,
                } = self.tablet
                else {
                    return Err(InputRefused("tablet update outside proximity"));
                };
                let next_tip_down = match update {
                    TabletUpdate::Poses(poses) => {
                        poses.poses().last().is_some_and(TabletPose::is_contact)
                    }
                    TabletUpdate::Buttons(_) => tip_down,
                };
                let mut next_buttons = held_buttons;
                for change in update.buttons() {
                    let bit = tablet_button_bit(change.button);
                    let held = next_buttons & bit != 0;
                    match (change.state, held) {
                        (ButtonState::Pressed, true) => {
                            return Err(InputRefused("tablet button already held"));
                        }
                        (ButtonState::Pressed, false) => next_buttons |= bit,
                        (ButtonState::Released, false) => {
                            return Err(InputRefused("release of unheld tablet button"));
                        }
                        (ButtonState::Released, true) => next_buttons &= !bit,
                    }
                }
                self.tablet = TabletState::InProximity {
                    tool,
                    tip_down: next_tip_down,
                    held_buttons: next_buttons,
                };
                Ok(())
            }
            TabletFrame::ProximityOut => {
                if !matches!(self.tablet, TabletState::InProximity { .. }) {
                    return Err(InputRefused("tablet proximity_out outside proximity"));
                }
                self.tablet = TabletState::OutOfProximity;
                Ok(())
            }
            TabletFrame::Gesture(TabletGesture::DoubleTap) => Ok(()),
        }
    }

    /// Idempotent focus leave: releases all held keys, buttons, locks, scroll phase, and tablet state.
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

    /// Atomic content delivery is valid in any focus state (bounds verified at wire boundary).
    pub fn on_deliver(&mut self, _deliver: &Deliver) -> Result<(), InputRefused> {
        Ok(())
    }

    /// Clears all tracked state (matching synchronous backend `ReleaseAll`).
    pub fn reset(&mut self) {
        self.keyboard = KeyboardFocus::Unfocused;
        self.held_buttons = 0;
        self.scroll_active = false;
        self.tablet = TabletState::OutOfProximity;
    }
}
