use super::FsDataChunk;
use super::ToolCall;
use super::ToolKind;
use crate::CodeModeNestedToolCall;
use crate::CodeModeToolKind;

// Far below the gRPC frame limit, including both envelopes and routing IDs.
const FS_CHUNK_BYTES: usize = 4 * 1024 * 1024;

fn is_fs_name(namespace: Option<&str>, name: &str) -> bool {
    namespace == Some("__mekugi_fs") && name == "call"
}

fn is_task_name(namespace: Option<&str>, name: &str) -> bool {
    namespace == Some("__mekugi_task") && name == "call"
}

impl CodeModeNestedToolCall {
    pub fn fs_operation(&self) -> Option<&str> {
        if self.tool_kind != CodeModeToolKind::Function
            || !is_fs_name(self.tool_name.namespace.as_deref(), &self.tool_name.name)
        {
            return None;
        }
        self.input.as_ref()?.get("op")?.as_str()
    }
}

impl ToolCall {
    pub fn is_fs_call(&self) -> bool {
        self.tool_kind == ToolKind::Function as i32
            && self
                .tool_name
                .as_ref()
                .is_some_and(|name| is_fs_name(name.namespace.as_deref(), &name.name))
    }

    pub fn is_task_call(&self) -> bool {
        self.tool_kind == ToolKind::Function as i32
            && self
                .tool_name
                .as_ref()
                .is_some_and(|name| is_task_name(name.namespace.as_deref(), &name.name))
    }
}

/// A lazily framed payload whose storage is released with its last chunk.
pub struct FsDataChunks {
    bytes: Vec<u8>,
    offset: usize,
}

impl FsDataChunks {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, offset: 0 }
    }
}

impl Iterator for FsDataChunks {
    type Item = FsDataChunk;

    fn next(&mut self) -> Option<Self::Item> {
        if self.offset >= self.bytes.len() {
            return None;
        }
        let end = self
            .bytes
            .len()
            .min(self.offset.saturating_add(FS_CHUNK_BYTES));
        let chunk = FsDataChunk {
            offset: self.offset as u64,
            total: self.bytes.len() as u64,
            data: self.bytes[self.offset..end].to_vec(),
        };
        self.offset = end;
        if end == self.bytes.len() {
            self.bytes = Vec::new();
        }
        Some(chunk)
    }
}

/// Holds only bytes actually received, never allocating from a claimed total.
#[derive(Default)]
pub struct FsChunkBuffer {
    total: Option<u64>,
    received: u64,
    parts: Vec<Vec<u8>>,
}

impl FsChunkBuffer {
    pub fn with_size(total: u64) -> Self {
        Self {
            total: Some(total),
            ..Self::default()
        }
    }

    pub fn push(&mut self, chunk: FsDataChunk) -> Result<Option<Vec<Vec<u8>>>, &'static str> {
        if chunk.data.is_empty()
            || chunk.data.len() > FS_CHUNK_BYTES
            || chunk.offset != self.received
            || self.total.is_some_and(|total| total != chunk.total)
            || chunk.total.saturating_sub(chunk.offset) < chunk.data.len() as u64
        {
            return Err("invalid fs callback chunk length or offset");
        }
        self.total = Some(chunk.total);
        self.received += chunk.data.len() as u64;
        self.parts.push(chunk.data);
        Ok((self.received == chunk.total).then(|| std::mem::take(&mut self.parts)))
    }
}
