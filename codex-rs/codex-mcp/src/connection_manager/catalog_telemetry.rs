//! Privacy-safe size telemetry for raw MCP tool catalogs.

use rmcp::model::Tool;
use serde::Serialize;
use std::io::Write;

pub(super) fn tool_definition_json_bytes<'a>(tools: impl Iterator<Item = &'a Tool>) -> usize {
    tools.map(serialized_json_bytes).sum()
}

pub(super) fn emit_binding_catalog(
    product_sku: &'static str,
    server_kind: &'static str,
    plugin_id: Option<&str>,
    catalog_source: &'static str,
    tool_count: usize,
    tool_definition_json_bytes: usize,
) {
    tracing::event!(
        target: "codex_otel.trace_safe",
        tracing::Level::INFO,
        event.name = "mcp.binding_catalog",
        product_sku,
        server_kind,
        plugin_id = plugin_id.unwrap_or(""),
        catalog_source,
        tool_count,
        tool_definition_json_bytes,
        "MCP binding catalog materialized"
    );
}

#[derive(Default)]
struct CountingWriter(usize);

impl Write for CountingWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0 += buffer.len();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn serialized_json_bytes<T: Serialize + ?Sized>(value: &T) -> usize {
    let mut writer = CountingWriter::default();
    if serde_json::to_writer(&mut writer, value).is_ok() {
        writer.0
    } else {
        0
    }
}
