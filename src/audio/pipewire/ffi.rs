//! PipeWire 0.3 / SPA FFI bindings and wire-stable SPA raw audio format pod builder.

#[allow(
    non_camel_case_types,
    non_upper_case_globals,
    non_snake_case,
    dead_code,
    clippy::all
)]
pub(crate) mod raw {
    include!(concat!(env!("OUT_DIR"), "/pipewire.rs"));
}

use std::sync::Once;

/// PipeWire wildcard target id (`PW_ID_ANY`).
pub(crate) const PW_ID_ANY: u32 = u32::MAX;

static PW_INIT: Once = Once::new();

/// Initializes `libpipewire` once per process.
pub(crate) fn init_once() {
    PW_INIT.call_once(|| {
        // SAFETY: `pw_init(NULL, NULL)` is safe to invoke once before creating loops/streams.
        unsafe { raw::pw_init(std::ptr::null_mut(), std::ptr::null_mut()) };
    });
}

fn s16_native_format() -> u32 {
    #[cfg(target_endian = "little")]
    {
        raw::SPA_AUDIO_FORMAT_S16_LE
    }
    #[cfg(target_endian = "big")]
    {
        raw::SPA_AUDIO_FORMAT_S16_BE
    }
}

/// 8-byte aligned SPA Object pod describing `SPA_TYPE_OBJECT_Format` (`SPA_PARAM_EnumFormat`)
/// for interleaved native-endian 16-bit signed PCM (`audio/raw`).
#[repr(C, align(8))]
pub(crate) struct RawAudioPod {
    words: [u32; 34],
}

impl RawAudioPod {
    /// Builds a SPA raw audio format pod for `rate` Hz and `channels` channels.
    pub(crate) fn new(rate: u32, channels: u32) -> Self {
        let mut words = [0u32; 34];
        // Outer spa_pod header: body size = 8 (object body) + 5 * 24 (aligned props) = 128 bytes.
        words[0] = 128;
        words[1] = raw::SPA_TYPE_Object;
        // spa_pod_object_body: object type + param id.
        words[2] = raw::SPA_TYPE_OBJECT_Format;
        words[3] = raw::SPA_PARAM_EnumFormat;

        let props: [(u32, u32, u32); 5] = [
            (
                raw::SPA_FORMAT_mediaType,
                raw::SPA_TYPE_Id,
                raw::SPA_MEDIA_TYPE_audio,
            ),
            (
                raw::SPA_FORMAT_mediaSubtype,
                raw::SPA_TYPE_Id,
                raw::SPA_MEDIA_SUBTYPE_raw,
            ),
            (
                raw::SPA_FORMAT_AUDIO_format,
                raw::SPA_TYPE_Id,
                s16_native_format(),
            ),
            (raw::SPA_FORMAT_AUDIO_rate, raw::SPA_TYPE_Int, rate),
            (raw::SPA_FORMAT_AUDIO_channels, raw::SPA_TYPE_Int, channels),
        ];

        for (i, (key, val_type, val)) in props.into_iter().enumerate() {
            let base = 4 + i * 6;
            words[base] = key;
            words[base + 1] = 0; // flags
            words[base + 2] = 4; // sizeof(uint32_t)
            words[base + 3] = val_type;
            words[base + 4] = val;
            words[base + 5] = 0; // 8-byte alignment pad
        }

        Self { words }
    }

    pub(crate) fn as_pod_ptr(&self) -> *const raw::spa_pod {
        self.words.as_ptr().cast()
    }
}
