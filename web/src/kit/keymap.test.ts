import { describe, expect, test } from "vitest";
import { ACTIONS, FIXED, type KeyPress, boundLetters, clash, conflicts, navLetters, fromEvent, rowIndex, rowKey, hint, label, match, normalize, parse, readOverrides, rebind, refusal, reserved, resolve, warning } from "./keymap";

interface Fixture {
  actions: unknown[];
  fixed: unknown[];
  normalize: { text: string; mac: boolean; normal: string | null }[];
  labels: { binding: string; mac: boolean; label: string; hint: string }[];
}
const fixture = Object.values(import.meta.glob<Fixture>("../../../fixtures/kit/keymap.json", { eager: true, import: "default" }))[0];

const press = (key: string, code: string, mods: Partial<KeyPress> = {}): KeyPress => ({ key, code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test("every action listed is taken somewhere", () => {
  const sources = Object.values(import.meta.glob<string>(["../**/*.tsx", "!../**/*.test.tsx"], { eager: true, query: "?raw", import: "default" })).join("\n");
  const taken = new Set([...sources.matchAll(/useShortcut\(\s*"(\w+)"/g)].map(([, id]) => id));
  // The sidebar's screens take theirs by name, and the list its pages' letters.
  const screens = ["tasks", "calendar", "schedules", "listPages"];
  expect(ACTIONS.map((action) => action.id).filter((id) => !taken.has(id) && !screens.includes(id))).toEqual([]);
});

describe("a binding", () => {
  test("parses to one spelling, modifiers in order", () => {
    expect(normalize("shift+alt+k", false)).toBe("Alt+Shift+K");
    expect(normalize("Ctrl+K", false)).toBe("Mod+K");
    expect(normalize("Cmd+K", true)).toBe("Mod+K");
    expect(normalize("Meta+K", true)).toBe("Mod+K");
    expect(normalize("Ctrl+K", true)).toBe("Ctrl+K");
    expect(normalize("alt+down", false)).toBe("Alt+ArrowDown");
    expect(normalize("esc", false)).toBe("Escape");
    expect(normalize("Mod++", false)).toBe("Mod++");
    expect(normalize("f5", false)).toBe("F5");
  });

  test("of a character Shift types keeps no Shift", () => {
    expect(normalize("Shift+?", false)).toBe("?");
    expect(normalize("?", false)).toBe("?");
    expect(normalize("Shift+1", false)).toBe("Shift+1");
  });

  test("that is not one is refused", () => {
    expect(parse("", false)).toBeUndefined();
    expect(parse("Ctrl+", false)).toBeUndefined();
    expect(parse("Hyper+K", false)).toBeUndefined();
    expect(parse("Ctrl+Banana", false)).toBeUndefined();
  });

  test("reads as the platform writes keys", () => {
    expect(label("Mod+K", true)).toBe("⌘K");
    expect(label("Mod+K", false)).toBe("Ctrl K");
    expect(label("Alt+Shift+1", true)).toBe("⌥⇧1");
    expect(label("Alt+ArrowDown", false)).toBe("Alt ↓");
  });
});

describe("a key press", () => {
  test("reads letters and digits from where they sit", () => {
    // ⌥N on a Mac types "˜"; Alt+Shift+1 types "!": both still read as their keys.
    expect(fromEvent(press("˜", "KeyN", { altKey: true }), true)).toBe("Alt+N");
    expect(fromEvent(press("!", "Digit1", { altKey: true, shiftKey: true }), false)).toBe("Alt+Shift+1");
    expect(fromEvent(press("k", "KeyK", { metaKey: true }), true)).toBe("Mod+K");
    expect(fromEvent(press("k", "KeyK", { ctrlKey: true }), false)).toBe("Mod+K");
    expect(fromEvent(press("k", "KeyK", { ctrlKey: true }), true)).toBe("Ctrl+K");
  });

  test("reads other keys from what they type, and with Alt from where they sit", () => {
    expect(fromEvent(press("?", "Slash", { shiftKey: true }), false)).toBe("?");
    expect(fromEvent(press("≤", "Comma", { altKey: true }), true)).toBe("Alt+,");
    expect(fromEvent(press("ArrowDown", "ArrowDown", { altKey: true }), false)).toBe("Alt+ArrowDown");
    expect(fromEvent(press("Escape", "Escape"), false)).toBe("Escape");
  });

  test("of a modifier alone is no binding", () => {
    expect(fromEvent(press("Shift", "ShiftLeft", { shiftKey: true }), false)).toBeUndefined();
    expect(fromEvent(press("Control", "ControlLeft", { ctrlKey: true }), false)).toBeUndefined();
  });
});

describe("the keymap", () => {
  test("binds every action to its defaults, with no conflicts and nothing the browser keeps", () => {
    for (const mac of [false, true]) {
      const keys = resolve({}, mac);
      expect(keys.size).toBe(ACTIONS.length);
      expect(conflicts(keys).size).toBe(0);
      for (const bound of keys.values()) for (const k of bound) expect(reserved(k, mac)?.kind).not.toBe("taken");
    }
    expect(resolve({}, false).get("switcher")).toEqual(["Mod+K"]);
    expect(resolve({}, false).get("focusComposer")).toEqual(["Enter"]);
    expect(resolve({}, false).get("back")).toEqual(["Backspace", "Alt+ArrowLeft"]);
  });

  test("matches a press to its action", () => {
    const keys = resolve({}, false);
    expect(match(keys, "Mod+K")).toBe("switcher");
    expect(match(keys, "?")).toBe("cheatSheet");
    expect(match(keys, "Alt+R")).toBe("markRead");
    expect(match(keys, "Mod+Y")).toBeUndefined();
  });

  test("finds actions that share a binding", () => {
    const overrides = rebind({}, "switcher", ["Alt+R"], false);
    const found = conflicts(resolve(overrides, false));
    expect([...found.entries()]).toEqual([["Alt+R", ["switcher", "markRead"]]]);
    // The first listed takes the key while they share it.
    expect(match(resolve(overrides, false), "Alt+R")).toBe("switcher");
  });

  test("keeps only what differs from the defaults", () => {
    let o = rebind({}, "switcher", ["Alt+P"], false);
    expect(o).toEqual({ switcher: ["Alt+P"] });
    o = rebind(o, "markRead", [], false);
    expect(o).toEqual({ switcher: ["Alt+P"], markRead: [] });
    expect(resolve(o, false).get("markRead")).toEqual([]);
    // Set back to its default, or reset, an action keeps nothing.
    expect(rebind(o, "switcher", ["ctrl+k"], false)).toEqual({ markRead: [] });
    expect(rebind(o, "markRead", undefined, false)).toEqual({ switcher: ["Alt+P"] });
  });

  test("reads back what was kept, dropping what is not an action or a key", () => {
    const kept = JSON.parse(JSON.stringify(rebind(rebind({}, "switcher", ["Alt+P"], false), "markRead", [], false)));
    expect(readOverrides(kept, false)).toEqual({ switcher: ["Alt+P"], markRead: [] });
    expect(readOverrides({ nope: ["Alt+P"], switcher: ["Ctrl+Nonsense", 4, "alt+p"], overview: "Alt+O" }, false)).toEqual({ switcher: ["Alt+P"] });
    expect(readOverrides(null, false)).toEqual({});
    expect(readOverrides([], false)).toEqual({});
  });

  test("knows what the browser keeps and what it would lose", () => {
    expect(reserved("Ctrl+T", false)).toEqual({ kind: "taken", what: "opens a tab" });
    expect(reserved("Mod+3", true)?.kind).toBe("taken");
    expect(reserved("Mod+,", true)?.kind).toBe("taken");
    expect(reserved("Mod+,", false)).toBeUndefined();
    expect(reserved("Ctrl+L", false)?.kind).toBe("browser");
    expect(reserved("Alt+2", false)?.kind).toBe("browser");
    expect(reserved("Alt+2", true)).toBeUndefined();
    expect(refusal("Ctrl+W", false)).toBe("The browser keeps Ctrl W: it closes the tab.");
    expect(refusal("Ctrl+L", false)).toBeUndefined();
    expect(warning("Ctrl+L", false)).toBe("It replaces the browser's own: it goes to the address bar.");
  });
});

describe("a key hint", () => {
  test("reads in symbols on a Mac", () => {
    expect(hint("Alt+N", true)).toBe("⌥N");
    expect(hint("Mod+Shift+K", true)).toBe("⌘⇧K");
    expect(hint("Alt+Shift+1", true)).toBe("⌥⇧1");
    expect(hint("Ctrl+Alt+J", true)).toBe("⌃⌥J");
    expect(hint("Alt+\\", true)).toBe("⌥\\");
    expect(hint("Escape", true)).toBe("Esc");
    expect(hint("/", true)).toBe("/");
  });

  test("reads in words joined by + elsewhere", () => {
    expect(hint("Alt+N", false)).toBe("Alt+N");
    expect(hint("Mod+Shift+K", false)).toBe("Ctrl+Shift+K");
    expect(hint("Alt+Shift+1", false)).toBe("Alt+Shift+1");
    expect(hint("Meta+J", false)).toBe("Win+J");
    expect(hint("Alt+ArrowDown", false)).toBe("Alt+↓");
    expect(hint("Mod++", false)).toBe("Ctrl++");
    expect(hint("Escape", false)).toBe("Esc");
  });

  test("reads back only actions and plugin screens", () => {
    // Keys kept from before for a removed action read back as nothing.
    expect(readOverrides({ leader: ["Alt+P"], chat1: ["Alt+1"], switcher: ["Alt+P"] }, false)).toEqual({ switcher: ["Alt+P"] });
    // A plugin screen's own keys read back.
    expect(readOverrides({ "nav:diff/changes": ["J"] }, false)).toEqual({ "nav:diff/changes": ["J"] });
  });
});

describe("single keys", () => {
  test("a screen's letter, Enter, and Backspace act alone, with no leader", () => {
    const keys = resolve({}, false);
    expect(match(keys, "O")).toBe("overview");
    expect(match(keys, "H")).toBe("history");
    expect(match(keys, "S")).toBe("settings");
    expect(match(keys, "Enter")).toBe("focusComposer");
    expect(match(keys, "Backspace")).toBe("back");
    expect(match(keys, "Alt+ArrowLeft")).toBe("back");
    expect(match(keys, "/")).toBe("searchChats");
    expect(match(keys, "Shift+R")).toBe("markAllRead");
    expect(match(keys, "Shift+U")).toBe("toggleListBy");
    // The list pages' letters start a row's key: no action of their own.
    expect(match(keys, "A")).toBeUndefined();
    expect(match(keys, "Z")).toBeUndefined();
  });

  test("no screen's letter is a list page's", () => {
    const keys = resolve({}, false);
    const pages = keys.get("listPages")!;
    expect(pages).toEqual(["A", "B", "Q", "W", "Y", "Z"]);
    for (const [id, bound] of keys) if (id !== "listPages") for (const k of bound) expect(pages, `${id} ${k}`).not.toContain(k);
  });
});

describe("a list's rows", () => {
  const pages = ["A", "B", "Q"];

  test("are 1–9, then each page's letter with 1–9", () => {
    const keys = Array.from({ length: 40 }, (_, i) => rowKey(i, pages));
    expect(keys.slice(0, 11)).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9", "A1", "A2"]);
    expect(keys[17]).toBe("A9");
    expect(keys[18]).toBe("B1");
    expect(keys[35]).toBe("Q9");
    // Past the last page, no key.
    expect(keys[36]).toBeUndefined();
  });

  test("read back to the row they name", () => {
    for (let i = 0; i < 36; i++) expect(rowIndex(rowKey(i, pages)!, pages)).toBe(i);
    expect(rowIndex("a3", pages)).toBe(11);
    expect(rowIndex("0", pages)).toBeUndefined();
    expect(rowIndex("C1", pages)).toBeUndefined();
    expect(rowIndex("A10", pages)).toBeUndefined();
  });

  test("keep their keys by place alone, whatever list they are in", () => {
    expect(rowKey(3, pages)).toBe("4");
    expect(rowKey(3, ["Z"])).toBe("4");
    expect(rowKey(12, ["Z"])).toBe("Z4");
  });
});

describe("refused keys", () => {
  const name = (id: string) => ACTIONS.find((a) => a.id === id)?.label ?? id;

  test("a key another action has, a digit, or a list page that is no letter", () => {
    const keys = resolve({}, false);
    expect(clash(keys, "switcher", "H", false, name)).toBe("H is already History.");
    expect(clash(keys, "switcher", "A", false, name)).toBe("A is already Rows past the ninth: a letter, then 1–9.");
    expect(clash(keys, "switcher", "3", false, name)).toBe("3 opens a row of the list.");
    expect(clash(keys, "listPages", "Shift+A", false, name)).toMatch(/single letter/);
    expect(clash(keys, "listPages", "O", false, name)).toBe("O is already Overview.");
    expect(clash(keys, "switcher", "Mod+K", false, name)).toBeUndefined();
    expect(clash(keys, "switcher", "J", false, name)).toBeUndefined();
  });
});

describe("plugin screens' letters", () => {
  const taken = boundLetters({}, false);

  test("keep clear of every bound letter and every list page", () => {
    expect([...taken].sort().join("")).toBe("abchklmnoqrstvwxyz");
  });

  test("take the first free letter of the title, else the last free one, and keep it as more arrive", () => {
    const first = navLetters([{ id: "nav:diff/changes", title: "Changes" }], taken);
    // C, H, and A are bound: G is free.
    expect(first).toEqual({ "nav:diff/changes": "g" });
    // A new plugin whose id sorts first, with the same first free letter, does not take it.
    const more = navLetters([{ id: "nav:aaa/graphs", title: "Graphs" }, { id: "nav:diff/changes", title: "Changes" }], taken, first);
    expect(more["nav:diff/changes"]).toBe("g");
    expect(more["nav:aaa/graphs"]).not.toBe("g");
    // Two new at once: the id first in order wins, wherever they are listed.
    const both = navLetters([{ id: "nav:z/b", title: "Gi" }, { id: "nav:a/a", title: "Ga" }], taken);
    expect(both).toEqual({ "nav:a/a": "g", "nav:z/b": "i" });
    expect(navLetters([{ id: "nav:a/a", title: "Ga" }, { id: "nav:z/b", title: "Gi" }], taken)).toEqual(both);
    // A title with no free letter takes the alphabet's last free one.
    expect(navLetters([{ id: "nav:x/y", title: "Ochstr" }], taken)["nav:x/y"]).toBe("u");
    const apps = navLetters([{ id: "nav:diff/changes", title: "Changes" }, { id: "nav:forges/forges", title: "Issues" }, { id: "nav:apps/apps", title: "Apps", key: "j" }], taken);
    expect(apps).toEqual({ "nav:diff/changes": "g", "nav:forges/forges": "i", "nav:apps/apps": "j" });
  });

  test("a plugin's own key goes ahead of the titles' letters when free", () => {
    // Resources asks for F, ahead of the E its title would take.
    expect(navLetters([{ id: "nav:resources/resources", title: "Resources", key: "f" }], taken)).toEqual({ "nav:resources/resources": "f" });
    // Ahead of a title whose first free letter it is, whatever the ids' order.
    expect(navLetters([{ id: "nav:a/files", title: "Files" }, { id: "nav:resources/resources", title: "Resources", key: "f" }], taken)).toEqual({ "nav:a/files": "i", "nav:resources/resources": "f" });
    // A key another binding has falls back to the title's rule.
    expect(navLetters([{ id: "nav:x/x", title: "Graphs", key: "o" }], taken)).toEqual({ "nav:x/x": "g" });
    // A letter kept for another entry stays its.
    expect(navLetters([{ id: "nav:a/files", title: "Files" }, { id: "nav:resources/resources", title: "Resources", key: "f" }], taken, { "nav:a/files": "f" })["nav:resources/resources"]).toBe("e");
  });

  test("a kept letter the owner binds elsewhere moves", () => {
    const owner = boundLetters(rebind({}, "switcher", ["G"], false), false);
    expect(navLetters([{ id: "nav:diff/changes", title: "Changes" }], owner, { "nav:diff/changes": "g" })).toEqual({ "nav:diff/changes": "e" });
  });

  test("resolve as the screen's key, unless the owner set one", () => {
    const navs = [{ id: "nav:diff/changes" as const, title: "Changes" }];
    expect(resolve({}, false, navs, { "nav:diff/changes": "g" }).get("nav:diff/changes")).toEqual(["G"]);
    expect(resolve({ "nav:diff/changes": ["Alt+G"] }, false, navs, { "nav:diff/changes": "g" }).get("nav:diff/changes")).toEqual(["Alt+G"]);
  });
});

describe("the kit's keymap", () => {
  test("is the table and grammar the fixture holds", () => {
    expect(ACTIONS).toEqual(fixture.actions);
    expect(FIXED).toEqual(fixture.fixed);
    for (const c of fixture.normalize) expect(normalize(c.text, c.mac), `${c.text} ${c.mac}`).toBe(c.normal ?? undefined);
    for (const c of fixture.labels) {
      expect(label(c.binding, c.mac)).toBe(c.label);
      expect(hint(c.binding, c.mac)).toBe(c.hint);
    }
  });

  test("reads Space and + presses as their keys", () => {
    expect(fromEvent(press(" ", "Space"), false)).toBe("Space");
    expect(fromEvent(press("+", "Equal", { shiftKey: true }), false)).toBe("+");
  });
});
