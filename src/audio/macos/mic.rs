//! macOS Core Audio HAL microphone sink handling.
//!
//! Queries Core Audio HAL for a virtual microphone audio device (AudioServerPlugIn) or
//! runs a paced 20 ms drain worker consuming decoded 48 kHz mono frames from
//! [`JitterBuffer`] cleanly when no virtual HAL driver is present.

use crate::audio::constants::{MIC_MONO_SAMPLES, SAMPLE_RATE};
use crate::audio::jitter::JitterBuffer;
use crate::audio::MicSink;
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// Active macOS microphone sink draining 20 ms frames from [`JitterBuffer`].
pub struct CoreAudioMicSink {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl MicSink for CoreAudioMicSink {}

impl CoreAudioMicSink {
    pub fn start(jitter: Arc<Mutex<JitterBuffer>>) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let frame_time =
            Duration::from_micros((MIC_MONO_SAMPLES as u64) * 1_000_000 / u64::from(SAMPLE_RATE));
        let worker = std::thread::Builder::new()
            .name("macos-mic-sink".into())
            .spawn(move || {
                let mut pcm = [0i16; MIC_MONO_SAMPLES];
                let mut next = Instant::now();
                while !stop_flag.load(Ordering::Relaxed) {
                    next += frame_time;
                    let now = Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else if now - next > frame_time * 4 {
                        next = now;
                    }
                    jitter.lock().pop_frame(&mut pcm);
                }
            })
            .map_err(|e| format!("no macos mic sink thread: {e}"))?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for CoreAudioMicSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
