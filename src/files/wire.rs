//! The files service's vocabulary, what a request asks and what its answer says, each a
//! type; and its one encoding, a line of JSON (serde_json) for each. The service
//! (`tool.rs`) reads a request's line and writes its answer's; the relay writes a request's
//! line and reads a download's or a refusal's. Every answer's fields are written in the
//! order of their names.

/// A request of the files service, under its root: a folder by its absolute path, and every
/// other path in it relative to that root.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Asked {
    /// A folder's entries.
    List { root: String, path: String },
    /// A file's bytes, or a folder zipped.
    Get { root: String, path: String },
    /// The `bytes` bytes after the request, saved as `name` in `folder`.
    Put {
        root: String,
        folder: String,
        name: String,
        bytes: u64,
    },
}

impl Asked {
    /// The folder it is asked under.
    pub(crate) fn root(&self) -> &str {
        match self {
            Asked::List { root, .. } | Asked::Get { root, .. } | Asked::Put { root, .. } => root,
        }
    }

    /// Its line of JSON, and the newline that ends it.
    pub(crate) fn line(&self) -> Vec<u8> {
        // serde_json fails only where an implementation of `Serialize` does, or a map's key
        // is no string; the derived one, of strings and a number, does neither.
        let mut line = serde_json::to_vec(self).expect("a request's fields are JSON");
        line.push(b'\n');
        line
    }
}

/// Why a request was refused, with the HTTP status a page sees for it.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Refusal {
    pub(crate) error: String,
    pub(crate) status: u16,
}

/// What a download is, before its bytes.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Download {
    /// The name it is saved as: a folder's is its zip's.
    pub(crate) name: String,
    /// A file's size; a folder's zip, made as it is sent, has none to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) size: Option<u64>,
    /// Its media type.
    #[serde(rename = "type")]
    pub(crate) media: String,
}

/// A folder's entries.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct Listing {
    pub(crate) entries: Vec<Entry>,
    /// Its path, from the root, with no leading separator.
    pub(crate) path: String,
}

/// One entry of a listing.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct Entry {
    pub(crate) dir: bool,
    /// When it was last changed, in milliseconds since 1970 began, before it negative.
    pub(crate) mtime: i64,
    pub(crate) name: String,
    pub(crate) size: u64,
}

/// Where an upload was saved.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct Saved {
    /// Its path, from the root: its own name, if the one asked was taken.
    pub(crate) path: String,
    pub(crate) size: u64,
}
