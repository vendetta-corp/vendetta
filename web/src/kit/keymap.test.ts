import { describe, expect, test } from "vitest";
import { ACTIONS, JUMP_FIXED, JUMP_LETTERS, type KeyPress, conflicts, jumpLabels, jumpLetter, navLetters, fromEvent, fuzzy, hint, label, match, normalize, parse, readOverrides, rebind, refusal, reserved, resolve, typesText, warning } from "./keymap";

const press = (key: string, code: string, mods: Partial<KeyPress> = {}): KeyPress => ({ key, code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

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

  test("without a modifier types text, so it waits outside fields", () => {
    expect(typesText("?", false)).toBe(true);
    expect(typesText("/", false)).toBe(true);
    expect(typesText("Shift+A", false)).toBe(true);
    expect(typesText("Alt+N", false)).toBe(false);
    expect(typesText("Escape", false)).toBe(false);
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
    expect(resolve({}, false).get("leader")).toEqual(["Alt+G"]);
  });

  test("matches a press to its action", () => {
    const keys = resolve({}, false);
    expect(match(keys, "Mod+K")).toBe("switcher");
    expect(match(keys, "?")).toBe("cheatSheet");
    expect(match(keys, "Alt+R")).toBe("markRead");
    expect(match(keys, "Mod+Y")).toBeUndefined();
  });

  test("finds actions that share a binding", () => {
    const overrides = rebind({}, "leader", ["Alt+R"], false);
    const found = conflicts(resolve(overrides, false));
    expect([...found.entries()]).toEqual([["Alt+R", ["leader", "markRead"]]]);
    // The first listed takes the key while they share it.
    expect(match(resolve(overrides, false), "Alt+R")).toBe("leader");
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
    expect(warning("Ctrl+L", false)).toBe("It replaces the browser’s own: it goes to the address bar.");
  });
});

describe("the switcher's match", () => {
  test("ranks a leading or whole-word match above letters scattered", () => {
    const names = ["web-shortcuts", "overview dashboard", "shared web tools", "wbs"];
    const ranked = names.map((n) => [n, fuzzy("web", n)] as const).filter(([, s]) => s !== undefined).sort((a, b) => b[1]! - a[1]!);
    expect(ranked.map(([n]) => n)).toEqual(["web-shortcuts", "shared web tools"]);
    expect(fuzzy("wbsc", "web-shortcuts")).toBeGreaterThan(0);
    expect(fuzzy("xyz", "web-shortcuts")).toBeUndefined();
    expect(fuzzy("", "anything")).toBe(0);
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

  test("screens, chats, and buttons have no keys of their own: jump mode reaches them", () => {
    const ids = ACTIONS.map((a) => a.id);
    expect(ids).toEqual(["leader", "switcher", "searchChats", "nextChat", "previousChat", "focusComposer", "markRead", "sendDraft", "closeChat", "cheatSheet"]);
    const bound = [...resolve({}, false).values()].flat();
    for (const gone of ["Alt+O", "Alt+J", "Alt+M", "Alt+N", "Alt+Shift+M", "Alt+,", "Alt+\\", "/", "Mod+Shift+F", ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => `Alt+Shift+${n}`)]) expect(bound).not.toContain(gone);
    // Keys kept from before for a removed action read back as nothing.
    expect(readOverrides({ overview: ["Alt+P"], chat1: ["Alt+1"], switcher: ["Alt+P"] }, false)).toEqual({ switcher: ["Alt+P"] });
  });
});

describe("jump mode", () => {
  const chats = (n: number) => Array.from({ length: n }, () => ({}));
  const prefixFree = (labels: string[]) => labels.every((a, i) => labels.every((b, j) => i === j || !b.startsWith(a)));

  test("its leader, Alt+G, is no other action's key", () => {
    const keys = resolve({}, false);
    expect(keys.get("leader")).toEqual(["Alt+G"]);
    expect(conflicts(keys).has("Alt+G")).toBe(false);
    expect(reserved("Alt+G", false)).toBeUndefined();
    expect(reserved("Alt+G", true)).toBeUndefined();
  });

  test("fixed screens keep their letters, wherever they sit and whatever else shows", () => {
    const one = jumpLabels([{}, { fixed: "calendar" }, {}, { fixed: "tasks" }, { fixed: "history" }]);
    expect(one[1]).toBe("c");
    expect(one[3]).toBe("t");
    expect(one[4]).toBe("h");
    const other = jumpLabels([{ fixed: "tasks" }, ...chats(40), { fixed: "calendar" }]);
    expect(other[0]).toBe("t");
    expect(other.at(-1)).toBe("c");
    expect(jumpLabels([{ fixed: "overview" }, { fixed: "settings" }])).toEqual(["o", "s"]);
  });

  test("chats take the letters left, home row first, never a fixed screen's", () => {
    const labels = jumpLabels([{ fixed: "master" }, ...chats(5)]);
    expect(labels).toEqual(["m", "d", "f", "g", "j", "k"]);
    const all = jumpLabels(chats(12)) as string[];
    for (const letter of Object.values(JUMP_FIXED)) expect(all).not.toContain(letter);
    expect(new Set(all).size).toBe(12);
  });

  test("past the letters, two-letter labels that no single letter starts", () => {
    const labels = jumpLabels([{ fixed: "calendar" }, { fixed: "tasks" }, ...chats(60)]);
    expect(labels.slice(0, 2)).toEqual(["c", "t"]);
    const rest = labels.slice(2) as string[];
    expect(rest.every((l) => !!l)).toBe(true);
    expect(new Set(rest).size).toBe(60);
    expect(prefixFree(labels as string[])).toBe(true);
    // The first chats keep single letters; the least handy free letters lead the pairs.
    expect(rest[0]).toBe("d");
    expect(rest.filter((l) => l.length === 1).length).toBeGreaterThan(5);
    expect(rest.at(-1)!.length).toBe(2);
    // More than 26 targets of any kind still clash nowhere.
    for (const n of [11, 12, 13, 26, 27, 200, 300]) {
      const many = jumpLabels([{ fixed: "settings" }, ...chats(n)]) as string[];
      expect(many.every((l) => !!l)).toBe(true);
      expect(new Set(many).size).toBe(n + 1);
      expect(prefixFree(many)).toBe(true);
    }
  });

  test("the open screen's buttons take digits, and never move a chat's letter", () => {
    const sidebar = [{ fixed: "tasks" }, ...chats(20)];
    const alone = jumpLabels(sidebar);
    const withButtons = jumpLabels([...sidebar, ...Array.from({ length: 30 }, () => ({ screen: true }))]);
    expect(withButtons.slice(0, sidebar.length)).toEqual(alone);
    const digits = withButtons.slice(sidebar.length) as string[];
    expect(digits.every((l) => /^[0-9]{1,2}$/.test(l))).toBe(true);
    expect(digits[0]).toBe("1");
    expect(new Set(digits).size).toBe(30);
    expect(prefixFree(withButtons as string[])).toBe(true);
    expect(jumpLabels(Array.from({ length: 9 }, () => ({ screen: true })))).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9"]);
  });

  test("a fixed screen twice keeps its letter once; targets past every pair get none", () => {
    expect(jumpLabels([{ fixed: "tasks" }, { fixed: "tasks" }])).toEqual(["t", undefined]);
    const free = 26 - new Set(Object.values(JUMP_FIXED)).size;
    const huge = jumpLabels(chats(free * 26 + 5));
    expect(huge.filter((l) => l === undefined).length).toBe(5);
  });

  test("reads a letter by where it sits, and nothing with a modifier", () => {
    expect(jumpLetter(press("C", "KeyC", { shiftKey: true }))).toBe("c");
    expect(jumpLetter(press("ц", "KeyW"))).toBe("w");
    expect(jumpLetter(press("c", "KeyC", { ctrlKey: true }))).toBeUndefined();
    expect(jumpLetter(press("1", "Digit1"))).toBe("1");
    expect(jumpLetter(press("!", "Digit1", { altKey: true }))).toBeUndefined();
    expect(jumpLetter(press("/", "Slash"))).toBeUndefined();
  });
});

describe("stable jump letters", () => {
  const rows = (n: number) => Array.from({ length: n }, () => ({}));
  // The header, the tabs, the layouts, and the screens, as the sidebar lists them, and a plugin's nav entry.
  const header = [
    { fixed: "markAllRead" },
    { fixed: "talkToMaster" },
    { fixed: "newAgent" },
    { fixed: "selectAgents" },
    { fixed: "settings" },
    { fixed: "overview" },
    { letter: "g" },
    { fixed: "tasks" },
    { fixed: "calendar" },
    { fixed: "schedules" },
    { fixed: "chats" },
    { fixed: "history" },
    { fixed: "tree" },
    { fixed: "projects" },
  ];

  test("whatever is not a list's item keeps one letter, whatever the list holds", () => {
    const lists: [string, { fixed?: string; letter?: string }[]][] = [
      ["the Chats list", [...header.slice(0, 10), { fixed: "master" }, ...rows(14), ...header.slice(10)]],
      ["the History list", [...header.slice(0, 12), ...rows(37), ...header.slice(12)]],
      ["an empty list", header],
      ["200 rows", [...header.slice(0, 10), ...rows(200), ...header.slice(10)]],
    ];
    const seen = new Map<string, string>();
    for (const [name, targets] of lists) {
      const labels = jumpLabels(targets);
      const mine = new Set<string>();
      targets.forEach((t, i) => {
        if (!t.fixed && !t.letter) return;
        const key = t.fixed ?? `letter:${t.letter}`;
        const label = labels[i]!;
        expect(label, `${key} in ${name}`).toHaveLength(1);
        mine.add(label);
        if (seen.has(key)) expect(label, `${key} in ${name}`).toBe(seen.get(key));
        else seen.set(key, label);
      });
      // The list's labels never start with one of theirs.
      const list = labels.filter((_, i) => !targets[i].fixed && !targets[i].letter) as string[];
      for (const l of list) expect(mine.has(l[0]), `${l} in ${name}`).toBe(false);
      for (const l of list) expect(Object.values(JUMP_FIXED) as string[]).not.toContain(l[0]);
    }
    expect(seen.get("markAllRead")).toBe("a");
    expect(seen.get("talkToMaster")).toBe("v");
    expect(seen.get("letter:g")).toBe("g");
  });

  test("a plugin's nav entry takes the first free letter of its title, and keeps it as more arrive", () => {
    const first = navLetters([{ id: "nav:diff/changes", title: "Changes" }]);
    // C, H, and A are kept by Calendar, History, and Mark all as read.
    expect(first).toEqual({ "nav:diff/changes": "g" });
    // A new plugin whose id sorts first, with the same first free letter, does not take it.
    const more = navLetters([{ id: "nav:aaa/graphs", title: "Graphs" }, { id: "nav:diff/changes", title: "Changes" }], first);
    expect(more["nav:diff/changes"]).toBe("g");
    expect(more["nav:aaa/graphs"]).not.toBe("g");
    // Two new at once: the id first in order wins, wherever they are listed.
    const both = navLetters([{ id: "nav:z/b", title: "Gb" }, { id: "nav:a/a", title: "Ga" }]);
    expect(both).toEqual({ "nav:a/a": "g", "nav:z/b": "b" });
    expect(navLetters([{ id: "nav:a/a", title: "Ga" }, { id: "nav:z/b", title: "Gb" }])).toEqual(both);
    // A title with no free letter takes the first free one on the home row.
    expect(navLetters([{ id: "nav:x/y", title: "Ochstr" }])["nav:x/y"]).toBe([...JUMP_LETTERS].find((l) => !(Object.values(JUMP_FIXED) as string[]).includes(l)));
  });
});
