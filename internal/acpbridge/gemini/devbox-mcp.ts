import type { GeminiMention } from "./gemini-web";

export type DevboxMcpMatchOptions = {
  mcpId?: string;
  mcpName?: string;
};

const DEFAULT_DEVBOX_NAME = "mekugi devbox";

/**
 * Resolve the enabled Mekugi Devbox custom MCP server from Gemini's SFvMZb
 * mention catalog. Fails closed (returns null) when not connected.
 */
export function resolveDevboxMcp(
  mentions: GeminiMention[],
  options?: DevboxMcpMatchOptions,
): GeminiMention | null {
  const customMcps = mentions.filter((m) => m.id.startsWith("custom_mcp__"));
  const explicitId = options?.mcpId?.trim();
  if (explicitId) {
    const normalized = explicitId.startsWith("custom_mcp__")
      ? explicitId
      : explicitId.startsWith("custom_mcp:")
        ? `custom_mcp__${explicitId.slice("custom_mcp:".length)}`
        : `custom_mcp__${explicitId}`;
    return customMcps.find((m) => m.id === normalized) ?? null;
  }

  const wantedName = (options?.mcpName?.trim() || DEFAULT_DEVBOX_NAME).toLowerCase();
  return (
    customMcps.find((m) => m.name.trim().toLowerCase() === wantedName) ??
    customMcps.find((m) => m.name.trim().toLowerCase().includes(wantedName)) ??
    null
  );
}
