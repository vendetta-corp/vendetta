// Keyboard shortcuts: the actions, their default keys, the owner's own, and how a key press reads.
// The table, the grammar, and the owner's keys are the kit's (crates/kit/src/keymap.rs); reading a
// key press and what the browser keeps stay here.
//
// A binding is written as its modifiers then its key, joined by "+": "Mod+K", "Alt+Shift+1", "?".
// "Mod" is ⌘ on a Mac and Ctrl elsewhere, so a binding means the same on both; "Ctrl" on a Mac
// and "Meta" elsewhere name the other key. Letters and digits are read from where the key sits,
// so Shift, Alt, and the layout never change them; other keys from what they type, so "?" is "?"
// however a layout reaches it.

import * as kit from "./rust";

export type ActionId =
  | "overview"
  | "tasks"
  | "calendar"
  | "schedules"
  | "settings"
  | "master"
  | "chats"
  | "history"
  | "back"
  | "searchChats"
  | "switcher"
  | "newAgent"
  | "selectAgents"
  | "markAllRead"
  | "toggleListBy"
  | "talkToMaster"
  | "command"
  | "nextChat"
  | "previousChat"
  | "nextWaiting"
  | "previousWaiting"
  | "listPages"
  | "focusComposer"
  | "markRead"
  | "sendDraft"
  | "closeChat"
  | "chatActions"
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

/** Every action, in the order Settings and the cheat sheet list them: the kit's table (`crates/kit/src/keymap.rs`). */
export const ACTIONS: readonly Action[] = JSON.parse(kit.keymapActions()) as Action[];

export const ACTION_IDS: ReadonlySet<string> = new Set(ACTIONS.map((a) => a.id));

/** Whether an id names something a key can be bound to: an action, or a plugin's screen. */
export function bindable(id: string): id is BindingId {
  return ACTION_IDS.has(id) || /^nav:.+/.test(id);
}

/** Keys the message box itself reads: listed beside the actions, never rebound. */
export const FIXED: readonly { label: string; keys: string[] }[] = JSON.parse(kit.keymapFixed()) as { label: string; keys: string[] }[];

const MODIFIERS = ["Mod", "Ctrl", "Alt", "Shift", "Meta"] as const;
type Modifier = (typeof MODIFIERS)[number];

export interface Chord {
  mods: ReadonlySet<Modifier>;
  key: string;
}

/**
 * Reads a binding on this platform: "Mod" and the platform's own name for it are one key.
 * Undefined for text that is not one key with modifiers, or only modifiers.
 */
export function parse(text: string, mac: boolean): Chord | undefined {
  const read = kit.keymapParse(text, mac);
  if (read === undefined) return undefined;
  const { mods, key } = JSON.parse(read) as { mods: Modifier[]; key: string };
  return { mods: new Set(mods), key };
}

/** A chord written in its one spelling: modifiers in a fixed order, then the key. */
export function format(chord: Chord): string {
  return [...MODIFIERS.filter((m) => chord.mods.has(m)), chord.key].join("+");
}

/** A binding in its one spelling on this platform, or undefined when it is none. */
export function normalize(text: string, mac: boolean): string | undefined {
  return kit.keymapNormalize(text, mac);
}

/** A key's own name, as a binding writes it. */
function keyName(text: string): string | undefined {
  return text === " " ? "Space" : parse(text, false)?.key;
}

/** Whether a key types a character Shift already chose, such as "?": its Shift is not its own. */
function typed(key: string): boolean {
  return key.length === 1 && !/[A-Z0-9]/.test(key);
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

/** A binding as the keys read on this platform: "⌘K" on a Mac, "Ctrl K" elsewhere. */
export function label(binding: string, mac: boolean): string {
  return kit.keymapLabel(binding, mac);
}

/** A binding as a key hint beside its control: "⌥⇧1" on a Mac, "Alt+Shift+1" elsewhere. */
export function hint(binding: string, mac: boolean): string {
  const key = `${mac}|${binding}`;
  let shown = hints.get(key);
  if (shown === undefined) {
    if (hints.size >= 256) hints.clear();
    shown = kit.keymapHint(binding, mac);
    hints.set(key, shown);
  }
  return shown;
}

/** Hints by binding: controls draw them on every render. */
const hints = new Map<string, string>();

/** The owner's own keys, by action or plugin screen: an empty list unbinds it. Only those that differ from the defaults are kept. */
export type Overrides = Partial<Record<BindingId, string[]>>;

/** A plugin's screen as the sidebar lists it. */
export interface NavEntry {
  id: NavId;
  title: string;
  /** The letter its plugin asks for (a contribution's `key`), taken ahead of the title's when free. */
  key?: string;
  /** Its letter, as the worker gave it. */
  letter?: string;
}

/**
 * Each action's keys, then each plugin screen's: the owner's where they set them, else the
 * defaults; a plugin screen's default is the letter `navLetters` gave it.
 */
export function resolve(overrides: Overrides, mac: boolean, navs: readonly NavEntry[] = [], letters: Readonly<Record<string, string>> = {}): Map<BindingId, string[]> {
  return new Map(JSON.parse(kit.keymapResolve(JSON.stringify(overrides), mac, JSON.stringify(navs), JSON.stringify(letters))) as [BindingId, string[]][]);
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

/** What setting one action's keys does: the overrides kept, defaults pruned. */
export function rebind(overrides: Overrides, id: BindingId, keys: string[] | undefined, mac: boolean): Overrides {
  return JSON.parse(kit.keymapRebind(JSON.stringify(overrides), id, JSON.stringify(keys ?? null), mac)) as Overrides;
}

/** Overrides as kept, read back: unknown actions and keys that are not keys are dropped. */
export function readOverrides(raw: unknown, mac: boolean): Overrides {
  let text: string | undefined;
  try {
    text = JSON.stringify(raw);
  } catch {
    return {};
  }
  return text === undefined ? {} : (JSON.parse(kit.keymapReadOverrides(text, mac)) as Overrides);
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
  const taken = TAKEN[k] ?? (/^Mod\+[1-9]$/.test(k) ? "switches tabs" : mac && k === "Mod+," ? "opens the browser's settings" : mac && k === "Mod+H" ? "hides the browser" : mac && k === "Mod+M" ? "minimizes the window" : undefined);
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
  return r.kind === "taken" ? `The browser keeps it: it ${r.what}.` : `It replaces the browser's own: it ${r.what}.`;
}

// MARK: Lists

/** Each row's key in a list: 1–9, then each page's letter with 1–9, in the pages' order; none past the last page. */
export function rowKey(index: number, pages: readonly string[]): string | undefined {
  return kit.keymapRowKey(index, [...pages]);
}

/** Which row a key opens, or undefined for one no row has. */
export function rowIndex(key: string, pages: readonly string[]): number | undefined {
  return kit.keymapRowIndex(key, [...pages]);
}

/**
 * Plugin screens' letters, by id: the letter the plugin asks for (`key`) when it is free, else the
 * first free letter of the title, else the alphabet's last free letter, decided once and kept, as
 * `kept` says, when more arrive; asked-for letters go before any title's. New ones go in id order,
 * so which wins a letter never depends on where an entry is listed. `taken` holds the letters
 * bound elsewhere. None once every letter is taken.
 */
export function navLetters(navs: readonly NavEntry[], taken: ReadonlySet<string>, kept: Readonly<Record<string, string>> = {}): Record<string, string> {
  return JSON.parse(kit.keymapNavLetters(JSON.stringify(navs), [...taken], JSON.stringify(kept))) as Record<string, string>;
}

/** The bare letters bound now, a plugin screen's own aside: what its letter keeps clear of. */
export function boundLetters(overrides: Overrides, mac: boolean): Set<string> {
  return new Set(kit.keymapBoundLetters(JSON.stringify(overrides), mac));
}

/** Whether this browser runs on a Mac, where Mod is ⌘. */
export const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
