import { acp, acpSessionKey } from "./acp.svelte";
import type { AttentionItem } from "./attention";
import { hub } from "./hub.svelte";
import { threadName } from "./listings";

// Scope and workspace filters only affect browsing, never attention requests.
export function nativeAttention(): AttentionItem[] {
  const items: AttentionItem[] = [];
  for (const machine of hub.machines) {
    if (machine.connection !== "open") continue;
    for (const row of machine.rows) {
      if (!row.thread.waiting) continue;
      for (const need of machine.needs(row.thread)) {
        items.push({
          ...need,
          key: JSON.stringify([row.key, need.kind]),
          title: threadName(row.thread),
          machine: machine.label,
          href: hub.threadLink(row),
        });
      }
    }
  }
  return items;
}

export function acpAttention(): AttentionItem[] {
  const items: AttentionItem[] = [];
  for (const row of acp.listedRows(hub.machines)) {
    const { owner, agentId, sessionId, thread } = row;
    if (!thread.waiting || !acp.isOpen(owner.id)) continue;
    const session = acp.forMachine(owner.id)?.sessions.get(acpSessionKey(agentId, sessionId));
    for (const request of session?.projection.pendingPermissions ?? []) {
      items.push({
        key: row.key + ":" + request.requestId,
        title: threadName(thread),
        machine: owner.label,
        href: acp.sessionLink(owner.id, agentId, sessionId),
        kind: "approval",
        label: row.agentLabel + " approval",
        detail: request.params.toolCall?.title,
      });
    }
  }
  return items;
}

const preference = "mekugi.browserNotifications";
function permission(): NotificationPermission | "unsupported" {
  return globalThis.isSecureContext && typeof Notification !== "undefined"
    ? Notification.permission
    : "unsupported";
}

export class BrowserNotifications {
  permission = $state(permission());
  enabled = $state(false);
  error = $state<string>();
  #shown = new Map<string, Notification>();

  constructor() {
    this.refresh();
  }

  refresh() {
    this.permission = permission();
    if (this.permission !== "granted") this.error = undefined;
    try {
      this.enabled = this.permission === "granted" && localStorage.getItem(preference) === "on";
    } catch {
      // Still allow opt-in for this tab.
    }
  }

  onStorage(event: StorageEvent) {
    if (event.key === preference || event.key === null) this.refresh();
  }

  async toggle(on: boolean) {
    this.error = undefined;
    this.permission = permission();
    if (on && this.permission === "unsupported") {
      this.error = "Browser notifications need a supported browser on HTTPS or localhost.";
      return;
    }
    if (on && this.permission !== "granted") {
      try {
        this.permission = await Notification.requestPermission();
      } catch {
        this.error = "Could not request permission. Check your browser’s site settings.";
        return;
      }
      if (this.permission === "denied")
        this.error = "Allow notifications in your browser’s site settings.";
      if (this.permission !== "granted") return;
    }
    this.#setEnabled(on);
  }

  #setEnabled(on: boolean) {
    this.enabled = on;
    try {
      localStorage.setItem(preference, on ? "on" : "off");
    } catch {
      this.error = "This choice applies until reload. Check your browser’s storage settings.";
    }
  }

  sync(items: AttentionItem[], open: (href: string) => void) {
    const pending = new Map(
      items.map((item) => [
        item.requestId == null ? item.key : JSON.stringify([item.key, item.requestId]),
        item,
      ]),
    );
    const removed = new Set<string>();
    for (const [key, notice] of this.#shown) {
      if (this.enabled && pending.has(key)) continue;
      removed.add(key);
      notice.close();
      this.#shown.delete(key);
    }
    if (!this.enabled) return;
    for (const [key, item] of pending) {
      // A generic status can precede the first request. Only that upgrade
      // is silent; additional requests in the same thread should still ring.
      const previous = this.#shown.get(key);
      const body = item.machine + " · " + item.label;
      if (previous?.title === item.title && previous.body === body) continue;
      try {
        // Keep questions, commands and approval details off the lock screen.
        const notice = new Notification(item.title, {
          body,
          tag: "mekugi:" + key,
          silent: !!previous || removed.delete(item.key),
        });
        this.#shown.set(key, notice);
        notice.addEventListener("click", (event) => {
          event.preventDefault();
          if (this.#shown.get(key) !== notice) return;
          window.focus();
          open(item.href);
          notice.close();
        });
      } catch {
        this.permission = permission();
        this.#setEnabled(false);
        this.error = "Browser notifications are unavailable here. In-app notifications stay on.";
        return;
      }
    }
  }
}
