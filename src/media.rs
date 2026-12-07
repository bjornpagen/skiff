//! What a file is, by its name: its media type, as the desktop's own table of them
//! (freedesktop.org's shared-mime-info, which GIO and xdg-open read) names the types of the
//! extensions here. `voxl open` names a file to the viewer with it, and `voxl files serve`
//! answers a file's bytes with it, so a viewer shows the file as the desktop would.

use std::path::Path;

/// What a file of no extension here is: shared-mime-info's own name for bytes it knows
/// nothing of.
pub(crate) const UNKNOWN: &str = "application/octet-stream";

/// Each extension, written in lower case, with its type as shared-mime-info names it: the
/// kinds of file a viewer shows (pages and what they load, pictures, documents, text,
/// sound and video). A name's extension is matched in any case, as shared-mime-info's
/// globs are.
const TYPES: [(&str, &str); 44] = [
    ("html", "text/html"),
    ("htm", "text/html"),
    ("xhtml", "application/xhtml+xml"),
    ("css", "text/css"),
    ("js", "text/javascript"),
    ("mjs", "text/javascript"),
    ("json", "application/json"),
    ("map", "application/json"),
    ("wasm", "application/wasm"),
    ("xml", "application/xml"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("heic", "image/heic"),
    ("bmp", "image/bmp"),
    ("ico", "image/vnd.microsoft.icon"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("log", "text/x-log"),
    ("md", "text/markdown"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("woff", "font/woff"),
    ("woff2", "font/woff2"),
    ("ttf", "font/ttf"),
    ("otf", "font/otf"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("aac", "audio/aac"),
    ("wav", "audio/x-wav"),
    ("ogg", "audio/ogg"),
    ("opus", "audio/x-opus+ogg"),
    ("flac", "audio/flac"),
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("zip", "application/zip"),
];

/// The media type of the file named `path`, by its extension: [`UNKNOWN`] for one that has
/// none here, or none at all.
pub(crate) fn of(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|x| x.to_str()) else {
        return UNKNOWN;
    };
    match TYPES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(ext))
    {
        Some((_, media)) => media,
        None => UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each extension is one type's, written in lower case, once; and a name is the type of
    /// its last extension in any case, a name with none (a dot that begins it, or ends it,
    /// is none) or one not in the table is unknown. Over every extension of the table in
    /// generated cases, after generated stems, and over extensions that are none.
    #[test]
    fn a_name_is_the_type_of_its_extension_in_any_case() {
        let mut seen = std::collections::HashSet::new();
        for (ext, media) in TYPES {
            assert_eq!(ext, ext.to_ascii_lowercase(), "{ext}");
            assert!(seen.insert(ext), "{ext} twice");
            assert!(media.contains('/'), "{media}");
        }
        let mut rng = crate::xorshift::Xorshift::new(0x9b05_688c_2b3e_6c1f);
        let stems = ["a", "report.final", "日本", "x y", "archive.tar"];
        for _ in 0..5_000 {
            let (ext, media) = TYPES[rng.below(TYPES.len() as u64) as usize];
            let cased: String = ext
                .chars()
                .map(|c| match rng.below(2) {
                    0 => c,
                    1.. => c.to_ascii_uppercase(),
                })
                .collect();
            let stem = stems[rng.below(stems.len() as u64) as usize];
            let name = format!("/d/{stem}.{cased}");
            assert_eq!(of(Path::new(&name)), media, "{name}");
        }
        for name in [
            "/d/README",
            "/d/.bashrc",
            "/d/a.",
            "/d/a.docx",
            "/d/a.html~",
            "/",
        ] {
            assert_eq!(of(Path::new(name)), UNKNOWN, "{name}");
        }
    }
}
