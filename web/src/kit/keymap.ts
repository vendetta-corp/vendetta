// Keyboard shortcuts: the actions, their default keys, the owner's own, and how a key press reads.
//
// A binding is written as its modifiers then its key, joined by "+": "Mod+K", "Alt+Shift+1", "?".
// "Mod" is ⌘ on a Mac and Ctrl elsewhere, so a binding means the same on both; "Ctrl" on a Mac
// and "Meta" elsewhere name the other key. Letters and digits are read from where the key sits,
// so Shift, Alt, and the layout never change them; other keys from what they type, so "?" is "?"
// however a layout reaches it.

export type ActionId = "leader" | "switcher" | "searchChats" | "nextChat" | "previousChat" | "focusComposer" | "markRead" | "sendDraft" | "closeChat" | "cheatSheet";

export interface Action {
  id: ActionId;
  label: string;
  group: "Go to" | "Chats" | "This chat" | "Help";
  keys: string[];
}

/**
 * Every action, in the order Settings and the cheat sheet list them. Screens, chats, and
 * buttons have no keys of their own: jump mode reaches them, with the letter their hint shows.
 */
export const ACTIONS: readonly Action[] = [
  { id: "leader", label: "Jump mode: a key on everything", group: "Go to", keys: ["Alt+G"] },
  { id: "switcher", label: "Jump to a chat", group: "Go to", keys: ["Mod+K"] },
  { id: "searchChats", label: "Search chats", group: "Chats", keys: ["Mod+Shift+K"] },
  { id: "nextChat", label: "Next chat", group: "Chats", keys: ["Alt+ArrowDown"] },
  { id: "previousChat", label: "Previous chat", group: "Chats", keys: ["Alt+ArrowUp"] },
  { id: "focusComposer", label: "Message box", group: "This chat", keys: ["Alt+I"] },
  { id: "markRead", label: "Mark as read", group: "This chat", keys: ["Alt+R"] },
  // Outside the message box, which keeps Shift+Enter for a new line.
  { id: "sendDraft", label: "Send the message, from anywhere but a text box", group: "This chat", keys: ["Shift+Enter"] },
  { id: "closeChat", label: "Close the chat", group: "This chat", keys: ["Escape"] },
  { id: "cheatSheet", label: "Keyboard shortcuts", group: "Help", keys: ["?"] },
];

export const ACTION_IDS: ReadonlySet<string> = new Set(ACTIONS.map((a) => a.id));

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
  const key = SYMBOLS[chord.key] ?? chord.key;
  return mac ? [...mods, key].join("") : [...mods, key].join(" ");
}

/** A binding as a key hint beside its control: "⌥⇧1" on a Mac, "Alt+Shift+1" elsewhere. */
export function hint(binding: string, mac: boolean): string {
  return mac ? label(binding, mac) : label(binding, mac).split(" ").join("+");
}

/** Whether a binding needs no modifier but Shift, so it would type into a field: there it waits. */
export function typesText(binding: string, mac: boolean): boolean {
  const chord = parse(binding, mac);
  if (!chord) return false;
  return !chord.mods.has("Mod") && !chord.mods.has("Ctrl") && !chord.mods.has("Alt") && !chord.mods.has("Meta") && chord.key !== "Escape" && !/^F\d+$/.test(chord.key);
}

/** The owner's own keys, by action: an empty list unbinds it. Only those that differ from the defaults are kept. */
export type Overrides = Partial<Record<ActionId, string[]>>;

/** Each action's keys: the owner's where they set them, else the defaults. */
export function resolve(overrides: Overrides, mac: boolean): Map<ActionId, string[]> {
  const map = new Map<ActionId, string[]>();
  for (const action of ACTIONS) {
    const keys = overrides[action.id] ?? action.keys;
    map.set(action.id, unique(keys.map((k) => normalize(k, mac)).filter((k): k is string => !!k)));
  }
  return map;
}

function unique(keys: string[]): string[] {
  return [...new Set(keys)];
}

/** The binding pressed, as an action, or undefined; the first listed wins a conflict. */
export function match(keys: ReadonlyMap<ActionId, string[]>, pressed: string): ActionId | undefined {
  for (const [id, bound] of keys) if (bound.includes(pressed)) return id;
  return undefined;
}

/** Every binding two or more actions share, with those actions in list order. */
export function conflicts(keys: ReadonlyMap<ActionId, string[]>): Map<string, ActionId[]> {
  const by = new Map<string, ActionId[]>();
  for (const [id, bound] of keys) for (const k of bound) by.set(k, [...(by.get(k) ?? []), id]);
  for (const [k, ids] of by) if (ids.length < 2) by.delete(k);
  return by;
}

/** What setting one action's keys does: the overrides kept, defaults pruned. */
export function rebind(overrides: Overrides, id: ActionId, keys: string[] | undefined, mac: boolean): Overrides {
  const next: Overrides = { ...overrides };
  const action = ACTIONS.find((a) => a.id === id);
  if (!action) return next;
  const normal = keys === undefined ? undefined : unique(keys.map((k) => normalize(k, mac)).filter((k): k is string => !!k));
  const defaults = unique(action.keys.map((k) => normalize(k, mac)!));
  if (normal === undefined || (normal.length === defaults.length && normal.every((k, i) => k === defaults[i]))) delete next[id];
  else next[id] = normal;
  return next;
}

/** Overrides as kept, read back: unknown actions and keys that are not keys are dropped. */
export function readOverrides(raw: unknown, mac: boolean): Overrides {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  let out: Overrides = {};
  for (const [id, keys] of Object.entries(raw as Record<string, unknown>)) {
    if (!ACTION_IDS.has(id) || !Array.isArray(keys)) continue;
    out = rebind(out, id as ActionId, keys.filter((k): k is string => typeof k === "string"), mac);
  }
  return out;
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
  "Alt+ArrowLeft": "goes back",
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
  Enter: "presses what has the focus",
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

/**
 * How well a query matches a name, for the switcher: higher is better, undefined when
 * the query's letters are not all in the name in order. Whole-word and leading matches
 * count most, then runs of letters together.
 */
export function fuzzy(query: string, name: string): number | undefined {
  const q = query.trim().toLowerCase();
  if (!q) return 0;
  const n = name.toLowerCase();
  const at = n.indexOf(q);
  if (at >= 0) return 1000 - at + (at === 0 || /[\s\-_/.]/.test(n[at - 1]) ? 500 : 0) - n.length / 100;
  let score = 0;
  let from = 0;
  let last = -2;
  for (const c of q) {
    if (c === " ") continue;
    const i = n.indexOf(c, from);
    if (i < 0) return undefined;
    score += i === last + 1 ? 10 : i === 0 || /[\s\-_/.]/.test(n[i - 1]) ? 8 : 1;
    last = i;
    from = i + 1;
  }
  return score - n.length / 100;
}

// MARK: Jump mode

/** The letters jump mode labels with, the home row first. */
export const JUMP_LETTERS = "asdfghjklqwertyuiopzxcvbnm";

/**
 * Everything that is not a list's item keeps its letter, so the same keys always reach it,
 * whatever the list, the tab, or the screen: the screens, the header's buttons, the tabs, and the
 * layouts. Their letters are kept out of the list's, present or not.
 */
export const JUMP_FIXED = {
  overview: "o",
  calendar: "c",
  tasks: "t",
  schedules: "r",
  history: "h",
  settings: "s",
  master: "m",
  newAgent: "n",
  markAllRead: "a",
  talkToMaster: "v",
  selectAgents: "x",
  chats: "l",
  tree: "u",
  projects: "p",
} as const;

export type JumpFixed = keyof typeof JUMP_FIXED;

/** The fixed screens as the cheat sheet names them, in its order. */
export const JUMP_FIXED_NAMES: readonly [JumpFixed, string][] = [
  ["overview", "Overview"],
  ["calendar", "Calendar"],
  ["tasks", "Tasks"],
  ["schedules", "Schedules"],
  ["history", "History"],
  ["settings", "Settings"],
  ["master", "Master"],
  ["newAgent", "New agent"],
  ["markAllRead", "Mark all as read"],
  ["talkToMaster", "Talk to Master"],
  ["selectAgents", "Select agents"],
  ["chats", "Chats"],
  ["tree", "Tree"],
  ["projects", "Projects"],
];

/**
 * Plugin nav entries' letters, by id: the first free letter of the title, decided once and kept,
 * as `kept` says, when more arrive. New ones go in id order, so which wins a letter never depends
 * on where an entry is listed. None once every letter is taken.
 */
export function navLetters(navs: readonly { id: string; title: string }[], kept: Readonly<Record<string, string>> = {}): Record<string, string> {
  const fixed = new Set<string>(Object.values(JUMP_FIXED));
  const out: Record<string, string> = {};
  const taken = new Set(fixed);
  const sorted = [...navs].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  for (const n of sorted) {
    const k = kept[n.id];
    if (k && JUMP_LETTERS.includes(k) && !taken.has(k)) {
      out[n.id] = k;
      taken.add(k);
    }
  }
  // Letters kept for entries not here now stay theirs, should they come back.
  for (const [id, k] of Object.entries(kept)) if (!navs.some((n) => n.id === id)) taken.add(k);
  for (const n of sorted) {
    if (out[n.id]) continue;
    const letter = [...n.title.toLowerCase()].find((l) => JUMP_LETTERS.includes(l) && !taken.has(l)) ?? [...JUMP_LETTERS].find((l) => !taken.has(l));
    if (!letter) continue;
    out[n.id] = letter;
    taken.add(letter);
  }
  return out;
}

/** The keys the open screen's own buttons take, so they never move a chat's letter. */
export const JUMP_DIGITS = "1234567890";

/** Labels for `count` targets from `alphabet`: single keys first, the last of them leading pairs once they run out. */
function prefixFree(alphabet: readonly string[], seconds: string, count: number): string[] {
  const prefixes = count <= alphabet.length ? 0 : Math.min(alphabet.length, Math.ceil((count - alphabet.length) / (seconds.length - 1)));
  const singles = alphabet.slice(0, alphabet.length - prefixes);
  return [...singles, ...alphabet.slice(alphabet.length - prefixes).flatMap((p) => [...seconds].map((l) => p + l))].slice(0, count);
}

/**
 * Each target's label in jump mode, in the order given: whatever is not a list's item its own
 * single letter (a fixed one, or `letter`, a plugin nav entry's), the list the letters none of
 * them keeps, home row first, and the open screen's buttons digits. When either runs out, its last
 * keys become the first of two, so no label starts another; none for targets past even those.
 */
export function jumpLabels(targets: readonly { fixed?: string; letter?: string; screen?: boolean }[]): (string | undefined)[] {
  const fixed: Record<string, string> = JUMP_FIXED;
  const reserved = new Set([...Object.values(fixed), ...targets.flatMap((t) => (t.letter ? [t.letter] : []))]);
  const free = [...JUMP_LETTERS].filter((l) => !reserved.has(l));
  const used = new Set<string>();
  const out: (string | undefined)[] = targets.map(() => undefined);
  const rest: number[] = [];
  const screen: number[] = [];
  targets.forEach((t, i) => {
    const letter = t.fixed !== undefined && Object.hasOwn(fixed, t.fixed) ? fixed[t.fixed] : t.screen ? undefined : t.letter;
    if (t.screen) screen.push(i);
    else if (letter === undefined) rest.push(i);
    else if (!used.has(letter)) {
      used.add(letter);
      out[i] = letter;
    }
  });
  prefixFree(free, JUMP_LETTERS, rest.length).forEach((l, n) => (out[rest[n]] = l));
  prefixFree([...JUMP_DIGITS], JUMP_DIGITS, screen.length).forEach((l, n) => (out[screen[n]] = l));
  return out;
}

/** The key a key press types in jump mode: a letter or digit with no modifier but Shift. */
export function jumpLetter(event: KeyPress): string | undefined {
  if (event.ctrlKey || event.altKey || event.metaKey) return undefined;
  const key = /^(?:Key([A-Z])|Digit([0-9])|Numpad([0-9]))$/.exec(event.code);
  return key ? (key[1] ?? key[2] ?? key[3]).toLowerCase() : undefined;
}

/** Whether this browser runs on a Mac, where Mod is ⌘. */
export const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
