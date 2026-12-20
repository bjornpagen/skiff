use std::path::{Path, PathBuf};

#[path = "src/viewer/generate.rs"]
mod viewer;

fn main() {
    println!("cargo:rerun-if-changed=src/viewer");
    viewer::check();
    let target = std::env::var("CARGO_CFG_TARGET_OS").expect("cargo sets CARGO_CFG_TARGET_OS");
    let libs = unix_libs(&target);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // libaom's AV1 encoder: the items src/av1/ uses and no others, in Rust's case, so the
    // module that includes them needs no lint of its own allowed.
    let mut b = bindgen::Builder::default()
        .header_contents(
            "aom.h",
            "#include <aom/aom_encoder.h>\n#include <aom/aomcx.h>\n",
        )
        .parse_callbacks(Box::new(RustCase))
        .prepend_enum_name(false)
        .derive_debug(false)
        .layout_tests(false);
    for item in AOM_ITEMS {
        b = b.allowlist_item(item);
    }
    for p in &libs.aom_includes {
        b = b.clang_arg(format!("-I{}", p.display()));
    }
    let aom = b.generate().expect("bindgen libaom").to_string();
    std::fs::write(out.join("aom.rs"), aom).unwrap();
    generate_aom_decoder(&out, &libs.aom_includes);
    if target == "linux" {
        generate_pipewire(&out, &libs.pipewire_includes);
    }
    bundle_web(&out);
    println!("cargo:rerun-if-changed=build.rs");
}

/// The libaom items src/av1/ uses, each by its whole name: functions, the macros it reads,
/// and the enums whose values it names (their other values are hidden, `AOM_VALUES`).
const AOM_ITEMS: &[&str] = &[
    "aom_codec_av1_cx",
    "aom_codec_enc_config_default",
    "aom_codec_enc_init_ver",
    "aom_codec_control",
    "aom_codec_encode",
    "aom_codec_get_cx_data",
    "aom_codec_get_global_headers",
    "aom_codec_destroy",
    "aom_img_wrap",
    "aom_active_map",
    "AOM_ENCODER_ABI_VERSION",
    "AOM_USAGE_REALTIME",
    "AOM_EFLAG_FORCE_KF",
    "AOM_FRAME_IS_KEY",
    "aome_enc_control_id",
    "aom_tune_content",
    "aom_color_primaries",
    "aom_transfer_characteristics",
    "aom_matrix_coefficients",
    "aom_color_range",
    "aom_superblock_size",
];

/// The enum values src/av1/ names: every other value of libaom's enums is left out of the
/// bindings, so none is bound unused.
const AOM_VALUES: &[&str] = &[
    "AOM_CODEC_OK",
    "AOM_CODEC_ERROR",
    "AOM_CODEC_CX_FRAME_PKT",
    "AOM_KF_DISABLED",
    "AOM_IMG_FMT_I420",
    "AOM_CONTENT_SCREEN",
    "AOM_CICP_CP_BT_709",
    "AOM_CICP_TC_SRGB",
    "AOM_CICP_MC_BT_601",
    "AOM_CR_FULL_RANGE",
    "AOME_SET_ACTIVEMAP",
    "AOME_SET_CPUUSED",
    "AV1E_SET_TUNE_CONTENT",
    "AV1E_SET_ENABLE_PALETTE",
    "AV1E_SET_ENABLE_INTRABC",
    "AV1E_SET_COEFF_COST_UPD_FREQ",
    "AV1E_SET_MODE_COST_UPD_FREQ",
    "AV1E_SET_MV_COST_UPD_FREQ",
    "AV1E_SET_DV_COST_UPD_FREQ",
    "AV1E_SET_ENABLE_REF_FRAME_MVS",
    "AV1E_SET_COLOR_PRIMARIES",
    "AV1E_SET_TRANSFER_CHARACTERISTICS",
    "AV1E_SET_MATRIX_COEFFICIENTS",
    "AV1E_SET_COLOR_RANGE",
    "AV1E_SET_ROW_MT",
    // Intentionally excluded (compile-time unrepresentable): AV1E_SET_TARGET_SEQ_LEVEL_IDX
    // activates libaom's HRD decoder_model_process_frame(), which aborts with assert(0) when
    // constant-quantiser realtime desktop bursts exceed a level's Main-tier MaxBitrate.
    "AV1E_SET_TILE_COLUMNS",
    "AV1E_SET_TILE_ROWS",
    "AV1E_SET_SUPERBLOCK_SIZE",
    "AOM_SUPERBLOCK_SIZE_64X64",
    "AV1E_SET_ENABLE_CDEF",
    "AV1E_SET_LOOPFILTER_CONTROL",
    "AV1E_SET_CDF_UPDATE_MODE",
];

/// Test-only decoder ABI version constant (the codec context, image, and color types are
/// already bound in `aom.rs`, avoiding duplicate `extern "C"` struct definitions).
fn generate_aom_decoder(out: &Path, include_paths: &[PathBuf]) {
    let mut b = bindgen::Builder::default()
        .header_contents(
            "aom_dec.h",
            "#include <aom/aom_decoder.h>\n#include <aom/aomdx.h>\n",
        )
        .parse_callbacks(Box::new(RustCase))
        .prepend_enum_name(false)
        .derive_debug(false)
        .layout_tests(false)
        .allowlist_var("AOM_DECODER_ABI_VERSION");
    for p in include_paths {
        b = b.clang_arg(format!("-I{}", p.display()));
    }
    let dec = b
        .generate()
        .expect("bindgen libaom decoder abi")
        .to_string();
    std::fs::write(out.join("aom_dec.rs"), dec).unwrap();
}

/// Names libaom's C items as Rust names its own, and binds only the enum values src/av1/
/// names: a type in upper camel case, without C's `_t` (`aom_codec_ctx_t` is
/// `AomCodecCtx`); functions, fields and constants are already in Rust's case.
#[derive(Debug)]
struct RustCase;

impl bindgen::callbacks::ParseCallbacks for RustCase {
    fn item_name(&self, item: bindgen::callbacks::ItemInfo) -> Option<String> {
        let words = item.name.trim_end_matches("_t").split('_');
        let camel = words
            .filter(|w| !w.is_empty())
            .map(|w| w[..1].to_ascii_uppercase() + &w[1..])
            .collect();
        matches!(item.kind, bindgen::callbacks::ItemKind::Type).then_some(camel)
    }

    fn enum_variant_behavior(
        &self,
        _enum_name: Option<&str>,
        variant: &str,
        _value: bindgen::callbacks::EnumVariantValue,
    ) -> Option<bindgen::callbacks::EnumVariantCustomBehavior> {
        (!AOM_VALUES.contains(&variant))
            .then_some(bindgen::callbacks::EnumVariantCustomBehavior::Hide)
    }
}

struct LibIncludes {
    aom_includes: Vec<PathBuf>,
    pipewire_includes: Vec<PathBuf>,
}

/// PipeWire items `src/audio/pipewire/` uses on Linux.
const PIPEWIRE_ITEMS: &[&str] = &[
    "pw_init",
    "pw_properties_new",
    "pw_thread_loop_new",
    "pw_thread_loop_destroy",
    "pw_thread_loop_start",
    "pw_thread_loop_stop",
    "pw_thread_loop_get_loop",
    "pw_stream_new_simple",
    "pw_stream_destroy",
    "pw_stream_connect",
    "pw_stream_dequeue_buffer",
    "pw_stream_queue_buffer",
    "pw_stream_events",
    "pw_stream_flags",
    "pw_stream_state",
    "pw_buffer",
    "spa_direction",
    "spa_buffer",
    "spa_data",
    "spa_chunk",
    "spa_pod",
    "spa_param_type",
    "spa_format",
    "spa_media_type",
    "spa_media_subtype",
    "spa_audio_format",
    "SPA_DIRECTION_INPUT",
    "SPA_DIRECTION_OUTPUT",
    "SPA_PARAM_EnumFormat",
    "SPA_TYPE_Object",
    "SPA_TYPE_Id",
    "SPA_TYPE_Int",
    "SPA_TYPE_OBJECT_Format",
    "SPA_FORMAT_mediaType",
    "SPA_FORMAT_mediaSubtype",
    "SPA_FORMAT_AUDIO_format",
    "SPA_FORMAT_AUDIO_rate",
    "SPA_FORMAT_AUDIO_channels",
    "SPA_MEDIA_TYPE_audio",
    "SPA_MEDIA_SUBTYPE_raw",
    "SPA_AUDIO_FORMAT_S16_LE",
    "SPA_AUDIO_FORMAT_S16_BE",
    "PW_VERSION_STREAM_EVENTS",
];

fn generate_pipewire(out: &Path, include_paths: &[PathBuf]) {
    let mut b = bindgen::Builder::default()
        .header_contents(
            "pipewire_skiff.h",
            "#include <pipewire/pipewire.h>\n\
             #include <spa/utils/type.h>\n\
             #include <spa/param/param.h>\n\
             #include <spa/param/format.h>\n\
             #include <spa/param/audio/raw.h>\n",
        )
        .prepend_enum_name(false)
        .derive_debug(false)
        .layout_tests(false);
    for item in PIPEWIRE_ITEMS {
        b = b.allowlist_item(item);
    }
    for p in include_paths {
        b = b.clang_arg(format!("-I{}", p.display()));
    }
    let pw = b.generate().expect("bindgen libpipewire-0.3").to_string();
    std::fs::write(out.join("pipewire.rs"), pw).unwrap();
}

/// Native library probing: libaom everywhere; libyuv, Opus, and PipeWire on Linux;
/// native Accelerate, ScreenCaptureKit, CoreGraphics, CoreVideo, CoreMedia, AppKit, IOKit,
/// AudioToolbox, CoreAudio, CoreFoundation, Foundation, and objc on macOS.
fn unix_libs(target: &str) -> LibIncludes {
    let aom = pkg_config::probe_library("aom").expect("aom");
    let mut others = Vec::new();
    let mut pipewire_includes = Vec::new();
    match target {
        "linux" => {
            match pkg_config::probe_library("libyuv") {
                Ok(lib) => others.push(lib),
                // libyuv's CMake install writes no libyuv.pc, so Arch's and Debian's packages
                // have none: link it from the default library path.
                Err(_) => println!("cargo:rustc-link-lib=yuv"),
            }
            others.push(pkg_config::probe_library("opus").expect("opus"));
            let pw = pkg_config::probe_library("libpipewire-0.3").expect("libpipewire-0.3");
            pipewire_includes = pw.include_paths.clone();
            others.push(pw);
        }
        "macos" => {
            for framework in [
                "Accelerate",
                "AppKit",
                "AudioToolbox",
                "CoreAudio",
                "CoreFoundation",
                "CoreGraphics",
                "CoreMedia",
                "CoreVideo",
                "Foundation",
                "IOKit",
                "ScreenCaptureKit",
            ] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
            println!("cargo:rustc-link-lib=objc");
        }
        _ => {}
    }
    // Embed library dirs so the binary runs outside the build shell.
    let dirs: Vec<_> = std::iter::once(&aom)
        .chain(others.iter())
        .flat_map(|lib| &lib.link_paths)
        .collect();
    for p in &dirs {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", p.display());
    }
    LibIncludes {
        aom_includes: aom.include_paths,
        pipewire_includes,
    }
}

/// Recursively walks `dir` and emits `cargo:rerun-if-changed` for every directory and file
/// so Cargo always rebuilds embedded web bundles when any TypeScript/JS asset changes.
fn emit_rerun_recursive(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|res| res.expect("read_dir entry"))
        .collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type().expect("file_type");
        if file_type.is_dir() {
            emit_rerun_recursive(&path);
        } else if file_type.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

/// Bundles the TypeScript web client (`web/src`) into `OUT_DIR/web`, which the server
/// embeds. `web/package.json`'s `"browser"` map redirects `validate_pb.js` to the tiny
/// `validate-stub.ts` so production `worker.js` omits the dead protovalidate descriptor
/// while `pnpm test` keeps full `protovalidate`. Needs `esbuild` on PATH (or `ESBUILD`).
fn bundle_web(out: &Path) {
    let esbuild = std::env::var("ESBUILD").unwrap_or_else(|_| "esbuild".into());
    let status = std::process::Command::new(&esbuild)
        .args([
            "client=web/src/client/main.ts",
            "worker=web/src/worker.ts",
            "audio=web/src/worklets/audio.ts",
            "mic=web/src/worklets/mic.ts",
            "--bundle",
            "--format=iife",
            "--target=es2022",
            "--minify",
            "--log-level=warning",
            "--alias:@bufbuild/protobuf=./web/src/gen/runtime/index.mjs",
            "--alias:@bufbuild/protobuf/codegenv2=./web/src/gen/runtime/codegenv2.mjs",
            "--alias:@bufbuild/protobuf/wire=./web/src/gen/runtime/wire.mjs",
            "--alias:@bufbuild/protobuf/wkt=./web/src/gen/runtime/wkt.mjs",
        ])
        .arg(format!("--outdir={}", out.join("web").display()))
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "running {esbuild} to bundle web/src failed ({e}); use nix-shell, or set ESBUILD"
            )
        });
    assert!(status.success(), "esbuild failed to bundle web/src");
    emit_rerun_recursive(Path::new("web/src"));
    println!("cargo:rerun-if-changed=web/package.json");
    println!("cargo:rerun-if-env-changed=ESBUILD");
}
