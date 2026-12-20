//! macOS Core Audio HAL microphone inspection and honest unavailability reporting.
//!
//! Publishing a virtual microphone on macOS requires an installed Core Audio
//! `AudioServerPlugIn` HAL driver; rather than silently discarding decoded PCM frames,
//! [`CoreAudioMicSink::start`] reports an explicit error so `AudioController` advertises
//! `AudioStatus::Unavailable`.

use crate::audio::jitter::JitterBuffer;
use crate::audio::{AudioError, MicSink, OnError};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::Arc;

type OSStatus = i32;
type AudioObjectID = u32;

const NO_ERR: OSStatus = 0;
const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
const K_AUDIO_OBJECT_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_OBJECT_ELEMENT_MAIN: u32 = 0;
const K_PROP_DEFAULT_INPUT_DEVICE: u32 = u32::from_be_bytes(*b"dIn ");
const K_PROP_DEVICES: u32 = u32::from_be_bytes(*b"dev#");

#[repr(C)]
struct AudioObjectPropertyAddress {
    m_selector: u32,
    m_scope: u32,
    m_element: u32,
}

extern "C" {
    fn AudioObjectGetPropertyDataSize(
        in_object_id: AudioObjectID,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OSStatus;
    fn AudioObjectGetPropertyData(
        in_object_id: AudioObjectID,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
}

/// Returns the number of Core Audio HAL devices currently registered on this macOS host.
pub fn hal_device_count() -> usize {
    let addr = AudioObjectPropertyAddress {
        m_selector: K_PROP_DEVICES,
        m_scope: K_AUDIO_OBJECT_SCOPE_GLOBAL,
        m_element: K_AUDIO_OBJECT_ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    // SAFETY: queries property byte size on `kAudioObjectSystemObject`.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
        )
    };
    if status != NO_ERR {
        return 0;
    }
    (size as usize) / std::mem::size_of::<AudioObjectID>()
}

/// Returns the Core Audio HAL default input device object ID, if any.
pub fn default_input_device() -> Option<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        m_selector: K_PROP_DEFAULT_INPUT_DEVICE,
        m_scope: K_AUDIO_OBJECT_SCOPE_GLOBAL,
        m_element: K_AUDIO_OBJECT_ELEMENT_MAIN,
    };
    let mut id: AudioObjectID = 0;
    let mut size = std::mem::size_of::<AudioObjectID>() as u32;
    // SAFETY: queries default input device AudioObjectID on system object.
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut id as *mut AudioObjectID).cast(),
        )
    };
    (status == NO_ERR && id != 0).then_some(id)
}

/// Uninhabited handle until a real macOS Core Audio `AudioServerPlugIn` virtual driver exists.
pub struct CoreAudioMicSink {
    _private: (),
}

impl MicSink for CoreAudioMicSink {}

impl CoreAudioMicSink {
    pub fn start(
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, String> {
        Self::start_typed(jitter, crate::audio::text_callback(on_error)).map_err(|e| e.to_string())
    }

    /// Starts the device and retains the underlying platform error.
    pub fn start_typed(
        _jitter: Arc<Mutex<JitterBuffer>>,
        _on_error: OnError,
    ) -> Result<Self, AudioError> {
        Err(super::CoreAudioError::MissingMicDriver.into())
    }
}
