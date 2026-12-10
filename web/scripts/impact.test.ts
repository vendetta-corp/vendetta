// bun test scripts/impact.test.ts: how scripts/impact.ts matches a change to what specs ran.
import { expect, test } from "bun:test";
import { type Entry, fold, scriptNeeds, styleNeeds } from "./impact";

const change = (path: string, before: string, after: string) => {
  const a = before.split("\n"), b = after.split("\n");
  const lines = { old: [] as number[], new: [] as number[] };
  // One hunk from the first differing line to the last.
  let top = 0;
  while (top < a.length && top < b.length && a[top] === b[top]) top++;
  let ea = a.length, eb = b.length;
  while (ea > top && eb > top && a[ea - 1] === b[eb - 1]) (ea--, eb--);
  for (let i = top; i < ea; i++) lines.old.push(i + 1);
  for (let i = top; i < eb; i++) lines.new.push(i + 1);
  return path.endsWith(".css") ? styleNeeds(path, before, after, lines) : scriptNeeds(path, before, after, lines);
};
const pairs = (need: ReturnType<typeof change>) => ("pairs" in need ? [...need.pairs].sort() : need);

const base = `import { a } from "./a";
type T = { x: number };
const LIMIT = 3;
export function Row() {
  return LIMIT + 1;
}
function other() {
  return 2;
}
class Store {
  items = [];
  load() {
    return 1;
  }
}
`;

test("a function's body is that function's", () => {
  expect(pairs(change("web/src/x.ts", base, base.replace("return 2;", "return 3;")))).toEqual(["web/src/x.ts#other"]);
});

test("imports, types, comments, and blank lines need nothing", () => {
  const after = base.replace('import { a } from "./a";', 'import { a, b } from "./a";\n// a note\n').replace("x: number", "x: string");
  expect(pairs(change("web/src/x.ts", base, after))).toEqual([]);
});

test("a new function or constant needs nothing until a caller changes", () => {
  expect(pairs(change("web/src/x.ts", base, base + "function more() {\n  return 4;\n}\nconst NEW = 5;\n"))).toEqual([]);
});

test("a changed constant is its readers'", () => {
  expect(pairs(change("web/src/x.ts", base, base.replace("LIMIT = 3", "LIMIT = 4")))).toEqual(["web/src/x.ts#Row"]);
});

test("a class member is its own; a new one is nothing's, or its class's when it may override", () => {
  const added = (text: string) => text.replace("  load() {", "  save() {\n    return 0;\n  }\n  load() {");
  expect(pairs(change("web/src/x.ts", base, base.replace("return 1;", "return 5;")))).toEqual(["web/src/x.ts#Store.load"]);
  expect(pairs(change("web/src/x.ts", base, added(base)))).toEqual([]);
  expect(pairs(change("web/src/x.ts", base, base.replace("items = [];", "items = [];\n  more = 0;")))).toEqual([]);
  expect(pairs(change("web/src/x.ts", base, base.replace("items = [];", "items = [1];")))).toEqual(["web/src/x.ts#Store"]);
  const sub = base.replace("class Store {", "class Store extends Base {");
  expect(pairs(change("web/src/x.ts", sub, added(sub)))).toEqual(["web/src/x.ts#Store"]);
});

test("code that runs as the module loads needs every spec", () => {
  expect(change("web/src/x.ts", base, base + "console.log(LIMIT);\n")).toHaveProperty("all");
  expect(change("web/src/x.ts", base, base.replace('import { a } from "./a";', 'import "./side.css";'))).toHaveProperty("all");
});

test("a mock route is its own", () => {
  const mock = `Bun.serve({\n  fetch(request) {\n    const url = new URL(request.url);\n    if (url.pathname === "/reset") {\n      return 1;\n    }\n    return 2;\n  },\n});\n`;
  expect(pairs(change("web/mock/x.ts", mock, mock.replace("return 1;", "return 3;")))).toEqual(["web/mock/x.ts#route /reset"]);
  expect(change("web/mock/x.ts", mock, mock.replace("return 2;", "return 4;"))).toHaveProperty("all");
});

test("a stylesheet's rule needs its classes; :root, keyframes, and bare elements need every spec", () => {
  const css = `:root {\n  --x: 1;\n}\n\n.composer .composer__attach {\n  color: red;\n}\n\n@keyframes spin {\n  to { rotate: 1turn; }\n}\nbutton {\n  margin: 0;\n}\n`;
  expect(change("web/src/styles/x.css", css, css.replace("color: red", "color: blue"))).toEqual({ selectors: [["composer", "composer__attach"]] });
  expect(change("web/src/styles/x.css", css, css.replace("--x: 1", "--x: 2"))).toHaveProperty("all");
  expect(change("web/src/styles/x.css", css, css.replace("1turn", "2turn"))).toHaveProperty("all");
  expect(change("web/src/styles/x.css", css, css.replace("margin: 0", "margin: 1px"))).toHaveProperty("all");
  expect(change("web/src/styles/x.css", css, css.replace("\n\n@keyframes", "\n/* spin,\n   twice */\n@keyframes"))).toEqual({ selectors: [] });
});

test("a spec's lines at one text fold into one that selects at least what each did", () => {
  const line = (commit: string, ran: Record<string, string[]>, dirty?: string[]): Entry => ({ spec: "e2e/a.spec.ts", hash: "h", tests: 2, seconds: 5, projects: ["chrome"], ran, commit, ...(dirty ? { dirty } : {}) });
  const history = {
    newest: (commits: string[]) => (commits.includes("new") ? "new" : commits[0]),
    between: (from: string, to: string) => (from === "gone" || to === "gone" ? null : new Set(["web/src/b.ts", "web/src/unrun.ts"])),
  };
  const a = line("old", { "web/src/a.ts": ["A", "A>f()"] }, ["web/src/a.ts"]);
  const b = { ...line("new", { "web/src/a.ts": ["A"], "web/src/b.ts": ["B"] }), tests: 3, projects: ["webkit"] };
  expect(fold([a, b, a], history)).toEqual({
    spec: "e2e/a.spec.ts", hash: "h", tests: 3, seconds: 5, projects: ["chrome", "webkit"],
    ran: { "web/src/a.ts": ["A", "A>f()"], "web/src/b.ts": ["B"] },
    commit: "new", dirty: ["web/src/a.ts", "web/src/b.ts"],
  });
  // A commit this clone lacks, or a line with none: every file counts as changed.
  expect(fold([a, line("gone", { "web/src/c.ts": ["C"] })], history).commit).toBeUndefined();
  expect(fold([a, { ...b, commit: undefined }], history).commit).toBeUndefined();
  expect(fold([a, a], history)).toEqual(a);
});

// The Rust kit: from a changed item to the WebAssembly exports that may behave differently.
import { follow, items, rustNeeds } from "./impact-rust";

const kit = `use crate::stop;

/// A Stop control.
#[derive(
    Clone, Debug,
)]
pub struct Control {
    pub label: String,
}

pub fn control(ms: i64) -> Control {
    Control { label: if ms > 0 { "Stopping".into() } else { "Stop".into() } }
}

fn unrelated() -> u8 {
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_works() {}
}
`;
const wasm = `use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = stopControl)]
pub fn stop_control(ms: f64) -> String {
    crate::stop::control(ms as i64).label
}

#[wasm_bindgen(js_name = Engine)]
pub struct WebEngine {}

#[wasm_bindgen(js_class = Engine)]
impl WebEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WebEngine {
        WebEngine {}
    }
    pub fn apply(&mut self) -> u8 {
        crate::stop::unrelated_two()
    }
}
`;
const crate = [{ path: "crates/kit/src/stop.rs", text: kit }, { path: "crates/kit/src/wasm.rs", text: wasm }];
const rust = (line: string) => {
  const at = kit.split("\n").findIndex((l) => l.includes(line)) + 1;
  const need = rustNeeds("crates/kit/src/stop.rs", kit, kit, { old: [at], new: [at] }, crate);
  return "all" in need ? need : [...need.exports].sort();
};

test("a Rust function's change reaches the exports that call it", () => {
  expect(rust('"Stopping"')).toEqual(["stopControl"]);
});

test("a struct's field, or a line of its multi-line derive, reaches what names the struct", () => {
  expect(rust("pub label")).toEqual(["stopControl"]);
  expect(rust("Clone, Debug,")).toEqual(["stopControl"]);
});

test("Rust tests, imports, and comments need nothing; an unused function no export", () => {
  expect(rust("fn it_works")).toEqual([]);
  expect(rust("use crate::stop")).toEqual([]);
  expect(rust("/// A Stop control")).toEqual([]);
  expect(rust("    1")).toEqual([]);
});

test("an exported class's methods are the class's, by its JavaScript name", () => {
  const engine = items(wasm).filter((i) => i.kind === "fn").map((i) => [i.name, i.js]);
  expect(engine).toEqual([["stop_control", "stopControl"], ["new", "Engine"], ["apply", "Engine"]]);
  expect([...follow(new Set(["unrelated_two"]), crate)]).toEqual(["Engine"]);
});
