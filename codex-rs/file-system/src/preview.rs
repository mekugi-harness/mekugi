use serde::Deserialize;
use serde::Serialize;
use std::sync::Arc;

use crate::FileSystemSandboxContext;

/// Observe one entry on the selected executor without following its final link.
/// The replay owner must evaluate workspace ignore rules before requesting
/// target contents. It reads those rule files through this same sandbox.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEntryRequest {
    pub path: String,
    pub sandbox: FileSystemSandboxContext,
    /// Resolved to the session temp root on the executor, never by replay.
    pub session_id: Option<codex_protocol::SessionId>,
    pub contents: bool,
    pub max_bytes: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewEntryKind {
    Missing,
    File,
    Directory,
    Symlink,
}

/// Bounded replay input, not evidence of an authored effect.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEntry {
    pub kind: PreviewEntryKind,
    pub mode: u32,
    /// Initial stat length, which can differ from readable bytes on virtual
    /// filesystems. copyFile uses this length rather than reading through EOF.
    pub size: u64,
    pub identity: Option<(u64, u64)>,
    /// Content write access for a file, or create/search access for a directory.
    /// For a missing entry this includes its name-specific creation policy.
    pub writable: bool,
    /// May change this name in its parent (create, unlink, or rename).
    pub entry_writable: bool,
    /// May change permissions on this object without following a final link.
    pub chmodable: bool,
    #[serde(default, rename = "dataBase64", with = "optional_base64")]
    pub bytes: Option<Arc<[u8]>>,
    pub children: Option<Arc<[String]>>,
    pub link: Option<String>,
    /// This directory qualifies for recursive removal without review. It says
    /// nothing about descendants, mountpoints, or Unix entry permissions.
    pub local_tree: bool,
    pub default_file_mode: u32,
    pub default_dir_mode: u32,
}

// Both executor hops use padded standard base64 and reject malformed padding.
mod optional_base64 {
    use std::sync::Arc;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::Deserialize;
    use serde::Deserializer;
    use serde::Serializer;

    pub(super) fn serialize<S: Serializer>(
        bytes: &Option<Arc<[u8]>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => serializer.serialize_some(&STANDARD.encode(bytes)),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Arc<[u8]>>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| STANDARD.decode(text).map(Arc::from))
            .transpose()
            .map_err(serde::de::Error::custom)
    }
}
