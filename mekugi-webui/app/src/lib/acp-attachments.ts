import type { AcpContentBlock, AcpPromptCapabilities } from "./acp-transport";
import type { AcpDraftImage, AcpDraftTextAttachment } from "./acp.svelte";
import { prepareAttachments, submissionAttachments, type PendingAttachment } from "./attachments";

function stripAttachmentPlaceholder(src: string, placeholder: string | undefined): string {
  if (!placeholder) return src;
  const idx = src.indexOf(placeholder);
  if (idx < 0) return src;
  const before = src.slice(0, idx);
  const after = src.slice(idx + placeholder.length);
  if (before.endsWith(" ") && after.startsWith(" ")) return before + after.slice(1);
  if ((!before || before.endsWith("\n")) && after.startsWith(" ")) return before + after.slice(1);
  if (before.endsWith(" ") && (!after || after.startsWith("\n")))
    return before.slice(0, -1) + after;
  return before + after;
}

// ACP can accept native audio or an embedded resource, but has no video block.
// Keep file markers in the prompt so a file-only message has a transcript label.
export async function prepareAcpDraft(
  text: string,
  items: PendingAttachment[],
  capabilities: AcpPromptCapabilities | undefined,
  signal: AbortSignal,
) {
  const uploads = await prepareAttachments(submissionAttachments(text, items), signal, () => {});
  const images: AcpDraftImage[] = [];
  const textAttachments: AcpDraftTextAttachment[] = [];
  const files: AcpContentBlock[] = [];
  for (const part of uploads) {
    if (part.source === "selection") {
      textAttachments.push({ name: part.name, text: part.data, source: part.path });
      continue;
    }
    if (part.source === "textUpload") {
      textAttachments.push({ name: part.name, text: part.data });
    } else if (part.source === "upload") {
      if (!capabilities?.image) throw new Error("This agent does not accept images.");
      const mimeType = part.mime || "image/png";
      images.push({
        id: String(images.length),
        name: part.name,
        mimeType,
        data: part.data,
        previewUrl: "data:" + mimeType + ";base64," + part.data,
      });
    } else if (part.source === "retained" && part.input.type === "file") {
      const { name, url } = part.input;
      const comma = url.indexOf(",");
      const mimeType = url.slice(5, comma).split(";")[0] || "application/octet-stream";
      const data = url.slice(comma + 1);
      const meta = { "mekugi.dev/attachment": { name, placeholder: part.placeholder } };
      if (mimeType.startsWith("audio/") && capabilities?.audio) {
        files.push({ type: "audio", data, mimeType, _meta: meta });
      } else if (capabilities?.embeddedContext) {
        const uri = "attachment://upload/" + encodeURIComponent(name);
        files.push({ type: "resource", resource: { uri, mimeType, blob: data }, _meta: meta });
      } else {
        throw new Error(name + ": this agent does not accept this file type.");
      }
      continue;
    } else {
      throw new Error("Attach a browser file instead of a host path for this agent.");
    }
    text = stripAttachmentPlaceholder(text, part.placeholder);
  }
  return { text: text.trim(), images, textAttachments, files };
}

// The bridge retains the original prompt. Do not send a second copy of the bytes.
export function acpQueuedFiles(prompt: AcpContentBlock[]): PendingAttachment[] {
  const files: PendingAttachment[] = [];
  for (const block of prompt) {
    if (block.type !== "resource" && block.type !== "audio") continue;
    const meta = block["_meta"]?.["mekugi.dev/attachment"];
    if (!meta) continue;
    const data = block.type === "audio" ? block.data : block.resource.blob;
    if (data === undefined) continue;
    const type = block.type === "audio" ? block.mimeType : block.resource.mimeType;
    const raw = atob(data);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    files.push({
      id: "file-" + files.length,
      file: new File([bytes], meta.name, { type }),
      placeholder: meta.placeholder,
    });
  }
  return files;
}
