const defaults = {
  Search: "Mod+K",
  Sidebar: "Mod+\\",
  Inspector: "Mod+.",
  Hooks: "Mod+Shift+H",
  Debug: "Mod+Shift+D",
  "Archive thread": "Mod+Shift+E",
  Dictate: "Control+Shift+Space",
};

export type Action = keyof typeof defaults;
export const actions = Object.keys(defaults) as Action[];
const storageKey = "mekugi.shortcuts";
const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

const keyLabels: Record<string, string> = {
  Mod: mac ? "⌘" : "Ctrl",
  Meta: "⌘",
  Control: mac ? "⌃" : "Ctrl",
  Alt: mac ? "⌥" : "Alt",
  Shift: "⇧",
  ArrowUp: "↑",
  ArrowDown: "↓",
  Enter: "↵",
  Escape: "Esc",
};

export function keycaps(binding: string) {
  return binding.split("+").map((key) => keyLabels[key] ?? key);
}

function chord(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229 || event.ctrlKey === event.metaKey) return;
  const key = event.key === " " ? "Space" : event.key.toUpperCase();
  if (key !== "Space" && !/^[A-Z0-9.,/;\\[\]\-=']$/.test(key)) return;
  return (
    (event.metaKey ? "Meta+" : "Control+") +
    (event.altKey ? "Alt+" : "") +
    (event.shiftKey ? "Shift+" : "") +
    key
  );
}

function find(bindings: typeof defaults, key: string) {
  const portable = key.replace(/^(Control|Meta)/, "Mod");
  return actions.find((action) => bindings[action] === key || bindings[action] === portable);
}

function load() {
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) ?? "null");
    if (
      saved &&
      actions.every(
        (action) =>
          typeof saved[action] === "string" &&
          /^(Control|Meta|Mod)\+(Alt\+)?(Shift\+)?(Space|.)$/.test(saved[action]),
      )
    )
      return Object.fromEntries(
        actions.map((action) => [action, saved[action]]),
      ) as typeof defaults;
  } catch {
    // Storage can be blocked or corrupt.
  }
  return { ...defaults };
}

class Shortcuts {
  bindings = $state(load());
  error = $state<string>();

  match(event: KeyboardEvent) {
    const key = chord(event);
    return key ? find(this.bindings, key) : undefined;
  }

  keys(action: Action) {
    return this.bindings[action].replace("Mod", mac ? "Meta" : "Control");
  }

  assign(action: Action, event: KeyboardEvent) {
    const key = chord(event);
    if (!key) return "Use Ctrl or Command with a letter, number, punctuation key or Space.";
    const used = find(this.bindings, key);
    if (used && used !== action) return "Already assigned to " + used + ".";
    this.bindings[action] = key;
    this.save();
  }

  reset() {
    this.bindings = { ...defaults };
    this.save();
  }

  private save() {
    try {
      localStorage.setItem(storageKey, JSON.stringify(this.bindings));
      this.error = undefined;
    } catch {
      this.error = "Shortcuts could not be saved and apply until reload.";
    }
  }
}

export const shortcuts = new Shortcuts();
