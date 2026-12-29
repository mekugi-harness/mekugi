import {
  selectionAppendix,
  skillOffset,
  textUploadFrames,
  type PendingAttachment,
} from "./attachments";
import type { UserInput } from "./protocol";
import type { RecoveryDraft, SelectedSkill } from "./semantic.svelte";

export function editableRecoveryPart(
  part: UserInput,
): part is Extract<UserInput, { type: "text" }> {
  return (
    part.type === "text" &&
    !part.text.startsWith(selectionAppendix) &&
    !textUploadFrames(part.text).length
  );
}

// Native input can carry file IDs, image detail and other fields a browser upload
// cannot reproduce. Keep the original part on the removable attachment.
function uploadPreview(
  input: Extract<UserInput, { type: "image" | "file" | "audio" }>,
  name: string,
) {
  if ("url" in input) {
    const match = /^data:([^;,]*)(?:;[^,]*)?;base64,/i.exec(input.url);
    if (match) {
      try {
        const bytes = Uint8Array.from(atob(input.url.slice(match[0].length)), (c) =>
          c.charCodeAt(0),
        );
        return new File([bytes], name, { type: match[1] });
      } catch {
        // An undecodable image still has its original native representation.
      }
    }
  }
  return new File([], name);
}

// A native text snapshot bundles files, each starting at byte zero.
// Reassemble its UTF-8 chunks so each marker controls just its own upload.
function unpackFiles(frames: string[], labels: string[]) {
  const files: { name: string; chunks: string[]; placeholder: string }[] = [];
  const remaining = new Set(labels);
  for (const frame of frames) {
    const end = frame.indexOf("\n");
    const header = frame.slice(0, end);
    const split = header.lastIndexOf(" (UTF-8 bytes ");
    if (end < 0 || split < 0) return;
    let name: unknown;
    try {
      name = JSON.parse(header.slice("Attached file ".length, split));
    } catch {
      return;
    }
    if (typeof name !== "string") return;
    if (header.startsWith(" (UTF-8 bytes 0:", split)) {
      const base = "[File " + name.replace(/[\r\n]/g, " ");
      const placeholder = remaining.has(base + "]")
        ? base + "]"
        : [...remaining].find(
            (label) => label.startsWith(base + " ") && /^\d+\]$/.test(label.slice(base.length + 1)),
          );
      if (!placeholder) return;
      remaining.delete(placeholder);
      files.push({ name, chunks: [], placeholder });
    }
    const file = files.at(-1);
    if (!file || file.name !== name) return;
    file.chunks.push(frame.slice(end + 1));
  }
  return files;
}

export function restoreInput(draft: RecoveryDraft) {
  const bodies = draft.input.filter(editableRecoveryPart);
  const text =
    draft.shell !== undefined ? "!" + draft.shell : bodies.map((part) => part.text).join("\n");
  const labels = bodies.flatMap(
    (part) => part.text_elements?.flatMap((e) => (e.placeholder ? [e.placeholder] : [])) ?? [],
  );
  const images = labels.filter((label) => label.startsWith("[Image "));
  const files = labels.filter((label) => label.startsWith("[File "));
  const fileLabels = new Map<UserInput, string>();
  for (const part of draft.input) {
    if (part.type !== "file" && part.type !== "localFile") continue;
    const name = part.type === "file" ? part.name : part.path;
    const base = "[File " + name.replace(/[\r\n]/g, " ");
    const at = files.findIndex(
      (label) =>
        label === base + "]" ||
        (label.startsWith(base + " ") && /^\d+\]$/.test(label.slice(base.length + 1))),
    );
    if (at >= 0) fileLabels.set(part, files.splice(at, 1)[0]);
  }
  const items: PendingAttachment[] = [];
  const skills: SelectedSkill[] = [];
  const nextId = () => draft.id + "-" + items.length;
  for (const part of draft.input) {
    switch (part.type) {
      case "skill": {
        const token = "$" + part.name;
        const start = skillOffset(text, token);
        if (start !== undefined) {
          skills.push({ name: part.name, path: part.path, start });
          break;
        }
        items.push({ id: nextId(), file: new File([], token), retained: part });
        break;
      }
      case "image": {
        const placeholder = images.shift();
        const name = placeholder?.slice(7, -1) || "Image";
        items.push({ id: nextId(), file: uploadPreview(part, name), placeholder, retained: part });
        break;
      }
      case "localImage":
        items.push({ id: nextId(), path: part.path, placeholder: images.shift(), retained: part });
        break;
      case "file":
        items.push({
          id: nextId(),
          file: uploadPreview(part, part.name),
          retained: part,
          placeholder: fileLabels.get(part),
        });
        break;
      case "localFile":
        items.push({
          id: nextId(),
          path: part.path,
          fileReference: true,
          binary: true,
          retained: part,
          placeholder: fileLabels.get(part),
        });
        break;
      case "mention":
      case "audio":
      case "localAudio": {
        const name =
          part.type === "mention" ? part.name : part.type === "audio" ? "Audio" : part.path;
        items.push({ id: nextId(), file: new File([], name), retained: part });
        break;
      }
      case "text": {
        if (part.text.startsWith(selectionAppendix)) {
          const sections = part.text.slice(selectionAppendix.length).split(/\n(?=- )/);
          for (const section of sections) {
            const label = labels.find(
              (l) => l.startsWith("[Selected ") && section.startsWith("- " + l.slice(10, -1)),
            );
            const retained = { ...part, text: selectionAppendix + section };
            items.push({
              id: nextId(),
              file: new File([section], "Selected text"),
              placeholder: label,
              reference: label ? "" : undefined,
              retained,
            });
          }
        } else {
          const frames = textUploadFrames(part.text);
          if (!frames.length) break;
          const uploads = files.length > 1 ? unpackFiles(frames, files) : undefined;
          if (uploads?.length) {
            for (const { name, chunks, placeholder } of uploads)
              items.push({ id: nextId(), file: new File(chunks, name), placeholder });
            break;
          }
          const placeholder = files.length === 1 ? files[0] : undefined;
          items.push({
            id: nextId(),
            file: new File([part.text], placeholder?.slice(6, -1) || "Text attachments"),
            placeholder,
            retained: part,
          });
        }
        break;
      }
    }
  }
  return {
    text,
    items,
    skills,
    restored: {
      clientUserMessageId: draft.clientUserMessageId ?? draft.id,
      responsesapiClientMetadata: draft.responsesapiClientMetadata,
      labels: labels.filter((l) => !items.some((item) => item.placeholder === l)),
    },
  };
}
