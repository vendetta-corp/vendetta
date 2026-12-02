// Keyboard shortcuts: the actions, their default keys, the owner's own, and how a key press reads.
//
// A binding is written as its modifiers then its key, joined by "+": "Mod+K", "Alt+Shift+1", "?".
// "Mod" is ⌘ on a Mac and Ctrl elsewhere, so a binding means the same on both; "Ctrl" on a Mac
// and "Meta" elsewhere name the other key. Letters and digits are read from where the key sits,
// so Shift, Alt, and the layout never change them; other keys from what they type, so "?" is "?"
// however a layout reaches it.

export type ActionId =
  | "overview"
  | "tasks"
  | "calendar"
  | "schedules"
  | "sharing"
  | "settings"
  | "master"
  | "chats"
  | "history"
  | "tree"
  | "projects"
  | "back"
  | "searchChats"
  | "switcher"
  | "newAgent"
  | "selectAgents"
  | "markAllRead"
  | "talkToMaster"
  | "command"
  | "nextChat"
  | "previousChat"
  | "listPages"
  | "focusComposer"
  | "markRead"
  | "sendDraft"
  | "closeChat"
  | "cheatSheet";

/** A plugin's screen in the sidebar, by its plugin and id: its key is decided as it first shows, and kept. */
export type NavId = `nav:${string}`;

/** What a key can be bound to: one of the app's actions, or a plugin's screen. */
export type BindingId = ActionId | NavId;

export type Group = "Go to" | "Chats" | "Lists" | "This chat" | "Help";

export interface Action {
  id: ActionId;
  label: string;
  group: Group;
  keys: string[];
}

/**
 * Every action, in the order Settings and the cheat sheet list them. Keys without Ctrl, Alt, or
 * ⌘ act whenever no text box has the caret; the digits open the list's rows, and `listPages`'
 * letters, each followed by a digit, the rows past the ninth.
 */
export const ACTIONS: readonly Action[] = [
  { id: "overview", label: "Overview", group: "Go to", keys: ["O"] },
  { id: "tasks", label: "Tasks", group: "Go to", keys: ["T"] },
  { id: "calendar", label: "Calendar", group: "Go to", keys: ["C"] },
  { id: "schedules", label: "Schedules", group: "Go to", keys: ["R"] },
  { id: "sharing", label: "Sharing", group: "Go to", keys: ["E"] },
  { id: "settings", label: "Settings", group: "Go to", keys: ["S"] },
  { id: "master", label: "Master", group: "Go to", keys: ["M"] },
  { id: "chats", label: "Chats", group: "Go to", keys: ["L"] },
  { id: "history", label: "History", group: "Go to", keys: ["H"] },
  { id: "tree", label: "Tree layout", group: "Go to", keys: ["U"] },
  { id: "projects", label: "Projects layout", group: "Go to", keys: ["P"] },
  { id: "back", label: "Back", group: "Go to", keys: ["Backspace", "Alt+ArrowLeft"] },
  { id: "searchChats", label: "Search chats", group: "Go to", keys: ["/"] },
  { id: "switcher", label: "Jump to a chat by name", group: "Go to", keys: ["Mod+K"] },
  { id: "newAgent", label: "New agent", group: "Chats", keys: ["N"] },
  { id: "selectAgents", label: "Select agents", group: "Chats", keys: ["X"] },
  { id: "markAllRead", label: "Mark all as read", group: "Chats", keys: ["Shift+R"] },
  { id: "talkToMaster", label: "Talk to Master", group: "Chats", keys: ["V"] },
  { id: "command", label: "Command", group: "Chats", keys: ["K"] },
  { id: "nextChat", label: "Next chat", group: "Chats", keys: ["Alt+ArrowDown"] },
  { id: "previousChat", label: "Previous chat", group: "Chats", keys: ["Alt+ArrowUp"] },
  { id: "listPages", label: "Rows past the ninth: a letter, then 1–9", group: "Lists", keys: ["A", "B", "Q", "W", "Y", "Z"] },
  { id: "focusComposer", label: "Message box", group: "This chat", keys: ["Enter"] },
  { id: "markRead", label: "Mark as read", group: "This chat", keys: ["Alt+R"] },
  // Outside the message box, which keeps Shift+Enter for a new line.
  { id: "sendDraft", label: "Send the message, from anywhere but a text box", group: "This chat", keys: ["Shift+Enter"] },
  { id: "closeChat", label: "Close the chat", group: "This chat", keys: ["Escape"] },
  { id: "cheatSheet", label: "Keyboard shortcuts", group: "Help", keys: ["?"] },
];

export const ACTION_IDS: ReadonlySet<string> = new Set(ACTIONS.map((a) => a.id));

/** Whether an id names something a key can be bound to: an action, or a plugin's screen. */
export function bindable(id: string): id is BindingId {
  return ACTION_IDS.has(id) || /^nav:.+/.test(id);
}

/** Keys the message box itself reads: listed beside the actions, never rebound. */
export const FIXED: readonly { label: string; keys: string[] }[] = [
  { label: "Send", keys: ["Enter"] },
  { label: "New line, in the message box", keys: ["Shift+Enter"] },
  { label: "Add to queue", keys: ["Mod+Enter"] },
  { label: "Leave the message box", keys: ["Escape"] },
];

const MODIFIERS = ["Mod", "Ctrl", "Alt", "Shift", "Meta"] as const;
type Modifier = (typeof MODIFIERS)[number];

export interface Chord {
  mods: ReadonlySet<Modifier>;
  key: string;
}

const NAMED: Record<string, string> = {
  esc: "Escape",
  escape: "Escape",
  enter: "Enter",
  return: "Enter",
  tab: "Tab",
  space: "Space",
  backspace: "Backspace",
  delete: "Delete",
  del: "Delete",
  home: "Home",
  end: "End",
  pageup: "PageUp",
  pagedown: "PageDown",
  up: "ArrowUp",
  down: "ArrowDown",
  left: "ArrowLeft",
  right: "ArrowRight",
  arrowup: "ArrowUp",
  arrowdown: "ArrowDown",
  arrowleft: "ArrowLeft",
  arrowright: "ArrowRight",
};

const MODIFIER_NAMES: Record<string, Modifier> = {
  mod: "Mod",
  cmd: "Mod",
  command: "Mod",
  ctrl: "Ctrl",
  control: "Ctrl",
  alt: "Alt",
  option: "Alt",
  opt: "Alt",
  shift: "Shift",
  meta: "Meta",
  super: "Meta",
  win: "Meta",
};

/** A key's own name: one character upper-cased, or a named key; none for what is not a key. */
function keyName(text: string): string | undefined {
  if (text.length === 1) return text === " " ? "Space" : text.toUpperCase();
  const named = NAMED[text.toLowerCase()];
  if (named) return named;
  if (/^f([1-9]|1[0-9]|2[0-4])$/i.test(text)) return text.toUpperCase();
  return undefined;
}

/** Whether a key types a character Shift already chose, such as "?": its Shift is not its own. */
function typed(key: string): boolean {
  return key.length === 1 && !/[A-Z0-9]/.test(key);
}

/**
 * Reads a binding on this platform: "Mod" and the platform's own name for it are one key.
 * Undefined for text that is not one key with modifiers, or only modifiers.
 */
export function parse(text: string, mac: boolean): Chord | undefined {
  const trimmed = text.trim();
  if (!trimmed) return undefined;
  // "+" alone, or last, is the key itself.
  const parts = trimmed === "+" ? ["+"] : trimmed.endsWith("++") ? [...trimmed.slice(0, -2).split("+"), "+"] : trimmed.split("+");
  const mods = new Set<Modifier>();
  for (const part of parts.slice(0, -1)) {
    const mod = MODIFIER_NAMES[part.trim().toLowerCase()];
    if (!mod) return undefined;
    mods.add(mod);
  }
  const key = keyName(parts.at(-1)!.trim() || parts.at(-1)!);
  if (!key) return undefined;
  // One key, one name: ⌘ is Mod on a Mac, Ctrl is Mod elsewhere.
  if (mac && mods.delete("Meta")) mods.add("Mod");
  if (!mac && mods.delete("Ctrl")) mods.add("Mod");
  if (typed(key)) mods.delete("Shift");
  return { mods, key };
}

/** A chord written in its one spelling: modifiers in a fixed order, then the key. */
export function format(chord: Chord): string {
  return [...MODIFIERS.filter((m) => chord.mods.has(m)), chord.key].join("+");
}

/** A binding in its one spelling on this platform, or undefined when it is none. */
export function normalize(text: string, mac: boolean): string | undefined {
  const chord = parse(text, mac);
  return chord ? format(chord) : undefined;
}

const CODE_KEYS: Record<string, string> = {
  Comma: ",",
  Period: ".",
  Slash: "/",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
  Minus: "-",
  Equal: "=",
  Backquote: "`",
};

/** What a keydown needs to be read as a chord. */
export interface KeyPress {
  key: string;
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

/** The binding a key press is, or undefined while only modifiers are down. */
export function fromEvent(event: KeyPress, mac: boolean): string | undefined {
  if (["Control", "Alt", "Shift", "Meta", "AltGraph", "OS", "Dead", "Unidentified", "Process"].includes(event.key) && !/^(Key|Digit)/.test(event.code)) return undefined;
  const mods = new Set<Modifier>();
  if (event.ctrlKey) mods.add(mac ? "Ctrl" : "Mod");
  if (event.metaKey) mods.add(mac ? "Mod" : "Meta");
  if (event.altKey) mods.add("Alt");
  if (event.shiftKey) mods.add("Shift");
  let key: string | undefined;
  const letter = /^Key([A-Z])$/.exec(event.code);
  const digit = /^(?:Digit|Numpad)([0-9])$/.exec(event.code);
  if (letter) key = letter[1];
  else if (digit) key = digit[1];
  // With Alt or Ctrl a punctuation key types something else, or nothing: where it sits names it.
  else if ((event.altKey || event.ctrlKey || event.metaKey) && CODE_KEYS[event.code]) key = CODE_KEYS[event.code];
  else key = keyName(event.key);
  if (!key) return undefined;
  if (typed(key) && !(event.altKey || event.ctrlKey || event.metaKey)) mods.delete("Shift");
  return format({ mods, key });
}

const SYMBOLS: Record<string, string> = { ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Escape: "Esc", Enter: "Enter", Backspace: "⌫", Space: "Space" };
const MAC_MODS: Record<Modifier, string> = { Mod: "⌘", Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Meta: "⌘" };
const PC_MODS: Record<Modifier, string> = { Mod: "Ctrl", Ctrl: "Ctrl", Alt: "Alt", Shift: "Shift", Meta: "Win" };

/** A binding as the keys read on this platform: "⌘K" on a Mac, "Ctrl K" elsewhere. */
export function label(binding: string, mac: boolean): string {
  const chord = parse(binding, mac);
  if (!chord) return binding;
  const names = mac ? MAC_MODS : PC_MODS;
  const mods = MODIFIERS.filter((m) => chord.mods.has(m)).map((m) => names[m]);
  // ⌫ is a Mac's name for it; elsewhere the key says Backspace.
  const key = (!mac && chord.key === "Backspace" ? "Backspace" : SYMBOLS[chord.key]) ?? chord.key;
  return mac ? [...mods, key].join("") : [...mods, key].join(" ");
}

/** A binding as a key hint beside its control: "⌥⇧1" on a Mac, "Alt+Shift+1" elsewhere. */
export function hint(binding: string, mac: boolean): string {
  return mac ? label(binding, mac) : label(binding, mac).split(" ").join("+");
}

/** The owner's own keys, by action or plugin screen: an empty list unbinds it. Only those that differ from the defaults are kept. */
export type Overrides = Partial<Record<BindingId, string[]>>;

/** A plugin's screen as the sidebar lists it. */
export interface NavEntry {
  id: NavId;
  title: string;
  /** The letter its plugin asks for (a contribution's `key`), taken ahead of the title's when free. */
  key?: string;
}

/**
 * Each action's keys, then each plugin screen's: the owner's where they set them, else the
 * defaults; a plugin screen's default is the letter `navLetters` gave it.
 */
export function resolve(overrides: Overrides, mac: boolean, navs: readonly NavEntry[] = [], letters: Readonly<Record<string, string>> = {}): Map<BindingId, string[]> {
  const map = new Map<BindingId, string[]>();
  for (const action of ACTIONS) {
    const keys = overrides[action.id] ?? action.keys;
    map.set(action.id, unique(keys.map((k) => normalize(k, mac)).filter((k): k is string => !!k)));
  }
  for (const nav of navs) {
    const keys = overrides[nav.id] ?? (letters[nav.id] ? [letters[nav.id].toUpperCase()] : []);
    map.set(nav.id, unique(keys.map((k) => normalize(k, mac)).filter((k): k is string => !!k)));
  }
  return map;
}

function unique(keys: string[]): string[] {
  return [...new Set(keys)];
}

/** The binding pressed, as an action, or undefined; the first listed wins a conflict. The list pages' letters are no action of their own. */
export function match(keys: ReadonlyMap<BindingId, string[]>, pressed: string): BindingId | undefined {
  for (const [id, bound] of keys) if (id !== "listPages" && bound.includes(pressed)) return id;
  return undefined;
}

/** Every binding two or more actions share, with those actions in list order. */
export function conflicts(keys: ReadonlyMap<BindingId, string[]>): Map<string, BindingId[]> {
  const by = new Map<string, BindingId[]>();
  for (const [id, bound] of keys) for (const k of bound) by.set(k, [...(by.get(k) ?? []), id]);
  for (const [k, ids] of by) if (ids.length < 2) by.delete(k);
  return by;
}

/** The defaults an id has, before the owner's: a plugin screen's none, as its letter is kept apart. */
function defaultsOf(id: BindingId, mac: boolean): string[] | undefined {
  const action = ACTIONS.find((a) => a.id === id);
  return action ? unique(action.keys.map((k) => normalize(k, mac)!)) : undefined;
}

/** What setting one action's keys does: the overrides kept, defaults pruned. */
export function rebind(overrides: Overrides, id: BindingId, keys: string[] | undefined, mac: boolean): Overrides {
  const next: Overrides = { ...overrides };
  if (!bindable(id)) return next;
  const normal = keys === undefined ? undefined : unique(keys.map((k) => normalize(k, mac)).filter((k): k is string => !!k));
  const defaults = defaultsOf(id, mac);
  if (normal === undefined || (defaults && normal.length === defaults.length && normal.every((k, i) => k === defaults[i]))) delete next[id];
  else next[id] = normal;
  return next;
}

/** Overrides as kept, read back: unknown actions and keys that are not keys are dropped. */
export function readOverrides(raw: unknown, mac: boolean): Overrides {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  let out: Overrides = {};
  for (const [id, keys] of Object.entries(raw as Record<string, unknown>)) {
    if (!bindable(id) || !Array.isArray(keys)) continue;
    out = rebind(out, id, keys.filter((k): k is string => typeof k === "string"), mac);
  }
  return out;
}

/**
 * Why `binding` cannot be `id`'s, or undefined when it can: a key another action has, a digit
 * (the list's rows take them), or a list page that is not a single letter.
 */
export function clash(keys: ReadonlyMap<BindingId, string[]>, id: BindingId, binding: string, mac: boolean, name: (id: BindingId) => string): string | undefined {
  const k = normalize(binding, mac);
  if (!k) return undefined;
  if (/^[1-9]$/.test(k)) return `${label(k, mac)} opens a row of the list.`;
  if (id === "listPages" && !/^[A-Z]$/.test(k)) return "A list page is a single letter, with no Shift, Ctrl, Alt, or ⌘.";
  for (const [other, bound] of keys) if (other !== id && bound.includes(k)) return `${label(k, mac)} is already ${name(other)}.`;
  return undefined;
}

export type Reserved = { kind: "taken" | "browser"; what: string };

const TAKEN: Record<string, string> = {
  "Mod+T": "opens a tab",
  "Mod+N": "opens a window",
  "Mod+W": "closes the tab",
  "Mod+Q": "quits the browser",
  "Mod+Shift+N": "opens a private window",
  "Mod+Shift+T": "reopens a closed tab",
  "Mod+Shift+W": "closes the window",
  "Mod+Tab": "switches tabs",
  "Mod+Shift+Tab": "switches tabs",
  "Mod+PageUp": "switches tabs",
  "Mod+PageDown": "switches tabs",
  "Alt+F4": "closes the window",
  F11: "goes full screen",
};

const BROWSER: Record<string, string> = {
  "Mod+L": "goes to the address bar",
  "Mod+R": "reloads",
  "Mod+Shift+R": "reloads",
  "Mod+F": "finds in the page",
  "Mod+G": "finds the next match",
  "Mod+P": "prints",
  "Mod+S": "saves the page",
  "Mod+D": "bookmarks the page",
  "Mod+H": "shows history",
  "Mod+J": "shows downloads",
  "Mod+O": "opens a file",
  "Mod+U": "shows the source",
  "Mod+C": "copies",
  "Mod+V": "pastes",
  "Mod+X": "cuts",
  "Mod+Z": "undoes",
  "Mod+A": "selects all",
  "Mod+Shift+I": "opens developer tools",
  "Mod+Shift+J": "opens developer tools",
  "Mod+Shift+C": "opens developer tools",
  "Mod+Shift+Delete": "clears browsing data",
  "Mod+=": "zooms in",
  "Mod+-": "zooms out",
  "Mod+0": "resets zoom",
  "Alt+ArrowRight": "goes forward",
  "Alt+Home": "opens the home page",
  "Alt+D": "goes to the address bar",
  "Alt+E": "opens the browser menu",
  "Alt+F": "opens the browser menu",
  F1: "opens help",
  F3: "finds the next match",
  F5: "reloads",
  F6: "goes to the address bar",
  F7: "turns on caret browsing",
  F12: "opens developer tools",
  Tab: "moves the focus",
  "Shift+Tab": "moves the focus",
  Space: "scrolls the page",
};

/** What the browser does with a binding first: "taken" never reaches the page, "browser" the page takes over. */
export function reserved(binding: string, mac: boolean): Reserved | undefined {
  const k = normalize(binding, mac);
  if (!k) return undefined;
  const taken = TAKEN[k] ?? (/^Mod\+[1-9]$/.test(k) ? "switches tabs" : mac && k === "Mod+," ? "opens the browser’s settings" : mac && k === "Mod+H" ? "hides the browser" : mac && k === "Mod+M" ? "minimizes the window" : undefined);
  if (taken) return { kind: "taken", what: taken };
  const browser = BROWSER[k] ?? (!mac && /^Alt\+[1-9]$/.test(k) ? "switches tabs" : undefined);
  return browser ? { kind: "browser", what: browser } : undefined;
}

/** A binding the recorder refuses: a lone modifier is not one, nor are keys only the browser gets. */
export function refusal(binding: string, mac: boolean): string | undefined {
  const r = reserved(binding, mac);
  return r?.kind === "taken" ? `The browser keeps ${label(binding, mac)}: it ${r.what}.` : undefined;
}

/** The words Settings shows under a binding that has a catch. */
export function warning(binding: string, mac: boolean): string | undefined {
  const r = reserved(binding, mac);
  if (!r) return undefined;
  return r.kind === "taken" ? `The browser keeps it: it ${r.what}.` : `It replaces the browser’s own: it ${r.what}.`;
}

// MARK: Lists

/** Each row's key in a list: 1–9, then each page's letter with 1–9, in the pages' order; none past the last page. */
export function rowKey(index: number, pages: readonly string[]): string | undefined {
  if (index < 9) return String(index + 1);
  const page = pages[Math.floor((index - 9) / 9)];
  return page ? `${page}${((index - 9) % 9) + 1}` : undefined;
}

/** Which row a key opens, or undefined for one no row has. */
export function rowIndex(key: string, pages: readonly string[]): number | undefined {
  const m = /^([A-Z]?)([1-9])$/.exec(key.toUpperCase());
  if (!m) return undefined;
  if (!m[1]) return Number(m[2]) - 1;
  const page = pages.indexOf(m[1]);
  return page < 0 ? undefined : 9 + page * 9 + Number(m[2]) - 1;
}

/** The letters a plugin's screen may take: never one a list page or another action has. */
const LETTERS = "abcdefghijklmnopqrstuvwxyz";

/**
 * Plugin screens' letters, by id: the letter the plugin asks for (`key`) when it is free, else the
 * first free letter of the title, else the alphabet's last free letter, decided once and kept, as
 * `kept` says, when more arrive; asked-for letters go before any title's. New ones go in id order,
 * so which wins a letter never depends on where an entry is listed. `taken` holds the letters
 * bound elsewhere. None once every letter is taken.
 */
export function navLetters(navs: readonly NavEntry[], taken: ReadonlySet<string>, kept: Readonly<Record<string, string>> = {}): Record<string, string> {
  const out: Record<string, string> = {};
  const used = new Set([...taken].map((l) => l.toLowerCase()));
  const sorted = [...navs].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  for (const n of sorted) {
    const k = kept[n.id];
    if (k && LETTERS.includes(k) && !used.has(k)) {
      out[n.id] = k;
      used.add(k);
    }
  }
  // Letters kept for entries not here now stay theirs, should they come back.
  for (const [id, k] of Object.entries(kept)) if (!navs.some((n) => n.id === id)) used.add(k);
  for (const n of sorted) {
    const k = n.key?.toLowerCase();
    if (out[n.id] || !k || !LETTERS.includes(k) || k.length !== 1 || used.has(k)) continue;
    out[n.id] = k;
    used.add(k);
  }
  for (const n of sorted) {
    if (out[n.id]) continue;
    const letter = [...n.title.toLowerCase()].find((l) => LETTERS.includes(l) && !used.has(l)) ?? [...LETTERS].reverse().find((l) => !used.has(l));
    if (!letter) continue;
    out[n.id] = letter;
    used.add(letter);
  }
  return out;
}

/** The bare letters bound now, a plugin screen's own aside: what its letter keeps clear of. */
export function boundLetters(overrides: Overrides, mac: boolean): Set<string> {
  const out = new Set<string>();
  for (const keys of resolve(overrides, mac).values()) for (const k of keys) if (/^[A-Z]$/.test(k)) out.add(k.toLowerCase());
  for (const [id, keys] of Object.entries(overrides)) if (id.startsWith("nav:")) for (const k of keys ?? []) if (/^[A-Z]$/i.test(k)) out.add(k.toLowerCase());
  return out;
}

/** Whether this browser runs on a Mac, where Mod is ⌘. */
export const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
