//! X11 physical keycode injection (`evdev + 8`), XTEST repeat (`Release+Press`),
//! XKB lock synchronization (`xkb_latch_lock_state`), and core autorepeat control.

use crate::keys::KeyUsage;
use crate::protocol::{Key, KeyState, Lock};
#[cfg(target_os = "linux")]
use x11rb::connection::RequestConnection as _;
#[cfg(target_os = "linux")]
use x11rb::protocol::xkb::{self, ConnectionExt as _};
#[cfg(target_os = "linux")]
use x11rb::protocol::xproto;
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// One low-level XTEST key action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStroke {
    Press(u8),
    Release(u8),
}

/// Converts a platform-neutral [`KeyUsage`] to its X11 keycode (`evdev + 8 <= 202`).
pub const fn x_keycode(usage: KeyUsage) -> u8 {
    usage.evdev() as u8 + 8
}

/// Whether `usage` is a modifier key (which never repeats under X11).
pub const fn is_modifier(usage: KeyUsage) -> bool {
    matches!(
        usage,
        KeyUsage::ControlLeft
            | KeyUsage::ControlRight
            | KeyUsage::ShiftLeft
            | KeyUsage::ShiftRight
            | KeyUsage::AltLeft
            | KeyUsage::AltRight
            | KeyUsage::MetaLeft
            | KeyUsage::MetaRight
    )
}

/// Plans the exact XTEST keystrokes for a validated [`Key`] event.
///
/// XTEST ignores a second `KEY_PRESS` on an already-pressed keycode, so `KeyState::Repeated`
/// emits `Release` followed by `Press` for non-modifiers (leaving the key held) and emits
/// nothing for modifiers.
pub fn plan_key(key: Key) -> Vec<KeyStroke> {
    let kc = x_keycode(key.usage);
    match key.state {
        KeyState::Pressed => vec![KeyStroke::Press(kc)],
        KeyState::Released => vec![KeyStroke::Release(kc)],
        KeyState::Repeated => {
            if is_modifier(key.usage) {
                Vec::new()
            } else {
                vec![KeyStroke::Release(kc), KeyStroke::Press(kc)]
            }
        }
    }
}

/// Computes `(affect_mask, value_mask)` for `xkb_latch_lock_state` synchronizing
/// `Lock::Caps` (`LockMask = 1 << 1`) and `Lock::Num` (`Mod2Mask = 1 << 4`).
pub fn lock_masks(locks: &[Lock]) -> (u16, u16) {
    const CAPS_MASK: u16 = 1 << 1; // xproto::ModMask::LOCK
    const NUM_MASK: u16 = 1 << 4; // xproto::ModMask::M2
    let affect = CAPS_MASK | NUM_MASK;
    let mut values = 0u16;
    for &lock in locks {
        match lock {
            Lock::Caps => values |= CAPS_MASK,
            Lock::Num => values |= NUM_MASK,
        }
    }
    (affect, values)
}

/// Synchronizes Caps Lock and Num Lock atomically via `xkb_latch_lock_state` without
/// synthesizing fake CapsLock/NumLock keystrokes into applications.
#[cfg(target_os = "linux")]
pub(crate) fn sync_locks(
    conn: &RustConnection,
    locks: &[Lock],
) -> Result<(), x11rb::errors::ConnectionError> {
    let (affect, values) = lock_masks(locks);
    conn.xkb_latch_lock_state(
        xkb::ID::USE_CORE_KBD.into(),
        xproto::ModMask::from(affect),
        xproto::ModMask::from(values),
        false,
        xkb::Group::M1,
        xproto::ModMask::from(0u16),
        false,
        0,
    )?;
    Ok(())
}

/// Queries whether Caps Lock (`ModMask::LOCK`) is currently locked on the core XKB keyboard.
#[cfg(target_os = "linux")]
pub(crate) fn caps_lock_active(conn: &RustConnection) -> Result<bool, x11rb::errors::ReplyError> {
    let reply = conn.xkb_get_state(xkb::ID::USE_CORE_KBD.into())?.reply()?;
    Ok(reply.locked_mods.contains(xproto::ModMask::LOCK))
}

/// Sets or clears Caps Lock (`ModMask::LOCK`) via fire-and-forget `xkb_latch_lock_state`,
/// preserving Num Lock and all latched modifiers (Control/Alt/Meta).
#[cfg(target_os = "linux")]
pub(crate) fn set_caps_lock(
    conn: &RustConnection,
    locked: bool,
) -> Result<(), x11rb::errors::ConnectionError> {
    let values = if locked {
        xproto::ModMask::LOCK
    } else {
        xproto::ModMask::from(0u16)
    };
    conn.xkb_latch_lock_state(
        xkb::ID::USE_CORE_KBD.into(),
        xproto::ModMask::LOCK,
        values,
        false,
        xkb::Group::M1,
        xproto::ModMask::from(0u16),
        false,
        0,
    )?;
    Ok(())
}

/// Disables X11 core keyboard autorepeat on every keycode, returning the prior 32-byte
/// bitmask so `finish` restores it on clean shutdown.
#[cfg(target_os = "linux")]
pub(crate) fn repeat_off(conn: &RustConnection) -> Result<[u8; 32], String> {
    let xkb = conn
        .xkb_use_extension(1, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    if !xkb.supported {
        return Err(format!(
            "XKB {}.{} older than 1.0",
            xkb.server_major, xkb.server_minor
        ));
    }
    let found = conn
        .xkb_get_controls(xkb::ID::USE_CORE_KBD.into())
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .per_key_repeat;
    set_repeat(conn, &[0; 32]).map_err(|e| e.to_string())?;
    Ok(found)
}

/// Sets the core keyboard's per-key autorepeat bitmask.
#[cfg(target_os = "linux")]
pub(crate) fn set_repeat(
    conn: &RustConnection,
    bits: &[u8; 32],
) -> Result<(), x11rb::errors::ConnectionError> {
    conn.send_trait_request_without_reply(xkb::SetControlsRequest {
        device_spec: xkb::ID::USE_CORE_KBD.into(),
        change_controls: xkb::Control::PER_KEY_REPEAT,
        per_key_repeat: std::borrow::Cow::Borrowed(bits),
        ..Default::default()
    })?;
    Ok(())
}
