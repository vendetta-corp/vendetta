// What a change to the Rust kit (crates/kit, crates/app-wire) means for the web e2e specs: the
// WebAssembly exports (`#[wasm_bindgen]`, crates/kit/src/wasm*.rs) that may now behave
// differently, found by following names from the changed items to the exports that use them.
//
// A changed line counts by the item it is in: a function by its name (a method with a common
// name, such as `new`, by its type's), a struct, enum, constant, or trait by its name; an
// attribute or doc line by the item it heads. Tests, comments, and `use` lines change nothing.
// Any item whose text names one of those names may behave differently too, and so on, to the
// exports. Names are matched as words, so this only ever finds more than calls do.

export type Item = {
  name: string;
  kind: "fn" | "type" | "impl" | "mod" | "use" | "macro";
  start: number; // first line, its attributes and doc comments included
  head: number; // the line its keyword is on
  end: number;
  /** For an `fn` inside `impl T`: T. */
  owner?: string;
  /** Its JavaScript name, for a `#[wasm_bindgen]` function or method. */
  js?: string;
  test?: boolean;
  text: string;
};

/** The text with comments, strings, and character literals blanked, newlines kept. */
export function blank(source: string): string {
  const out = source.split("");
  const n = source.length;
  const wipe = (from: number, to: number) => {
    for (let k = from; k < to && k < n; k++) if (out[k] !== "\n") out[k] = " ";
  };
  let i = 0;
  while (i < n) {
    const c = source[i], d = source[i + 1];
    if (c === "/" && d === "/") {
      const end = source.indexOf("\n", i);
      const to = end < 0 ? n : end;
      wipe(i, to);
      i = to;
    } else if (c === "/" && d === "*") {
      let depth = 1, j = i + 2;
      while (j < n && depth) {
        if (source[j] === "/" && source[j + 1] === "*") (depth++, (j += 2));
        else if (source[j] === "*" && source[j + 1] === "/") (depth--, (j += 2));
        else j++;
      }
      wipe(i, j);
      i = j;
    } else if ((c === "r" || (c === "b" && d === "r")) && /^b?r(#*)"/.test(source.slice(i, i + 40)) && !/[\w]/.test(source[i - 1] ?? "")) {
      const m = /^b?r(#*)"/.exec(source.slice(i))!;
      const close = `"${m[1]}`;
      const end = source.indexOf(close, i + m[0].length);
      const to = end < 0 ? n : end + close.length;
      wipe(i + m[0].length, to - close.length);
      i = to;
    } else if (c === '"') {
      let j = i + 1;
      while (j < n && source[j] !== '"') j += source[j] === "\\" ? 2 : 1;
      wipe(i + 1, j);
      i = j + 1;
    } else if (c === "'") {
      // A character literal ('a', '\n', '\u{1F600}'), never a lifetime ('a).
      const m = /^'(\\u\{[0-9a-fA-F]+\}|\\.|[^\\'])'/u.exec(source.slice(i, i + 14));
      if (m) {
        wipe(i + 1, i + m[0].length - 1);
        i += m[0].length;
      } else i++;
    } else i++;
  }
  return out.join("");
}

const lineAt = (text: string) => {
  const starts = [0];
  for (let i = 0; i < text.length; i++) if (text[i] === "\n") starts.push(i + 1);
  return (offset: number) => {
    let lo = 0, hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= offset) lo = mid;
      else hi = mid - 1;
    }
    return lo + 1;
  };
};

const ITEM = /\b(fn|struct|enum|union|trait|type|const|static|impl|mod|use|macro_rules!)(?![\w$])\s*/g;

/** A file's items, nested ones (methods, a module's) after the one holding them. */
export function items(source: string): Item[] {
  const clean = blank(source);
  const line = lineAt(source);
  const rows = source.split("\n");
  const out: Item[] = [];
  const close = (open: number): number => {
    let depth = 0;
    for (let j = open; j < clean.length; j++) {
      if (clean[j] === "{") depth++;
      else if (clean[j] === "}" && --depth === 0) return j;
    }
    return clean.length - 1;
  };
  // Items at one level of nesting, from `from` to `to`: each skips past its own body.
  const scan = (from: number, to: number, owner: string | undefined, test: boolean) => {
    ITEM.lastIndex = from;
    let at = from;
    for (let m = ITEM.exec(clean); m && m.index < to; m = ITEM.exec(clean)) {
      if (m.index < at) continue;
      const keyword = m[1];
      if (keyword === "const" && /^\s*(unsafe\s+)?fn\b/.test(clean.slice(m.index + 5))) continue; // const fn: the fn names it
      const rest = clean.slice(m.index + m[0].length);
      const name = keyword === "impl" ? implTarget(rest) : /^([A-Za-z_][\w]*)/.exec(rest)?.[1] ?? "";
      // Its end: its body's closing brace, or the `;` that ends it. A const's or static's
      // value may hold `<<` or `<`: only brackets count there.
      const angles = keyword !== "const" && keyword !== "static";
      let end = m.index + m[0].length;
      let depth = 0, bodyOpen = -1;
      for (; end < clean.length; end++) {
        const ch = clean[end];
        if (ch === "(" || ch === "[" || (angles && ch === "<")) depth++;
        else if ((ch === ")" || ch === "]" || (angles && ch === ">" && clean[end - 1] !== "-" && clean[end - 1] !== "=")) && depth > 0) depth--;
        else if (ch === "{" && (depth === 0 || !angles)) {
          bodyOpen = end;
          end = close(end);
          if (!angles) {
            // A const's value in braces: it ends at its `;`.
            while (end < clean.length && clean[end] !== ";") end++;
          }
          break;
        } else if (ch === ";" && depth === 0) break;
      }
      const head = line(m.index);
      let start = head;
      // Its attributes and doc comments above it, a multi-line attribute's lines too.
      for (;;) {
        const above = rows[start - 2] ?? "";
        if (start > 1 && /^\s*(\/\/\/|#\[.*\]\s*$)/.test(above)) start--;
        else if (start > 1 && /\]\s*$/.test(above)) {
          // The last line of a multi-line attribute: up to its `#[`.
          let open = start - 2;
          while (open > 0 && start - open < 30 && !/^\s*#\[/.test(rows[open - 1])) open--;
          if (open > 0 && /^\s*#\[/.test(rows[open - 1])) start = open;
          else break;
        } else break;
      }
      const attrs = rows.slice(start - 1, head - 1).join("\n");
      const isTest = test || /#\[cfg\(test\)\]|#\[test\]/.test(attrs);
      // An exported function by its JavaScript name; a method of an exported class, by the class's.
      const cls = owner === undefined ? undefined : out.find((i) => i.kind === "impl" && i.name === owner && i.js !== undefined && i.start <= head && head <= i.end);
      const js = cls ? cls.js : owner === undefined && /wasm_bindgen/.test(attrs) ? (/js_name\s*=\s*"?(\w+)/.exec(attrs)?.[1] ?? name) : undefined;
      const kind: Item["kind"] = keyword === "fn" ? "fn" : keyword === "impl" ? "impl" : keyword === "mod" ? "mod" : keyword === "use" ? "use" : keyword === "macro_rules!" ? "macro" : "type";
      const item: Item = { name, kind, start, head, end: line(end), text: clean.slice(m.index, end + 1), test: isTest };
      if (kind === "fn" && owner) item.owner = owner;
      if (kind === "impl" && /wasm_bindgen/.test(attrs)) item.js = /js_class\s*=\s*"?(\w+)/.exec(attrs)?.[1] ?? name;
      if (kind === "fn" && js) item.js = js;
      out.push(item);
      if (bodyOpen >= 0 && (kind === "impl" || kind === "mod" || (kind === "type" && keyword === "trait"))) {
        scan(bodyOpen + 1, end, kind === "mod" ? undefined : name, isTest);
      }
      at = end + 1;
      ITEM.lastIndex = at;
    }
  };
  scan(0, clean.length, undefined, false);
  return out;
}

/** `impl<T> Trait for Type<T> {` → Type; `impl Type {` → Type. */
function implTarget(rest: string): string {
  const head = rest.slice(0, rest.search(/[{;]/));
  const generic = head.replace(/^<[^{]*?>\s*/, "");
  const target = /\bfor\s+([&\w:]+)/.exec(generic)?.[1] ?? /^([&\w:]+)/.exec(generic.trim())?.[1] ?? "";
  return target.replace(/^&/, "").split("::").pop() ?? "";
}

/** Method names too common to follow by name alone: their type's name stands for them. */
const COMMON = new Set(["new", "default", "from", "fmt", "clone", "eq", "ne", "hash", "len", "is_empty", "get", "into", "as_str", "to_string", "parse", "apply", "update", "build", "run", "deserialize", "serialize", "cmp", "partial_cmp", "drop", "next", "deref", "as_ref", "try_from", "from_str", "index", "iter", "set", "remove", "insert", "push", "clear", "name", "value", "id", "kind", "key"]);

export type Source = { path: string; text: string };

/**
 * What a change to a Rust file of the kit needs: every spec (with why), or the JavaScript names
 * of the WebAssembly exports that may behave differently.
 */
export function rustNeeds(path: string, before: string | null, after: string | null, lines: { old: number[]; new: number[] }, crate: Source[]): { all: string } | { exports: Set<string> } {
  const seeds = new Set<string>();
  const side = (text: string | null, changed: number[]): string | null => {
    if (text === null) return null;
    const list = items(text);
    const rows = text.split("\n");
    for (const n of changed) {
      const row = rows[n - 1]?.trim() ?? "";
      if (!row || /^\/\//.test(row) || /^(pub(\([^)]*\))?\s+)?use\s/.test(row) || /^[})\],;]*$/.test(row) && !list.some((i) => i.start <= n && n <= i.end)) continue;
      const holding = list.filter((i) => i.start <= n && n <= i.end);
      if (holding.some((i) => i.test)) continue;
      // The innermost: a method before its impl.
      const inner = holding.sort((a, b) => (b.start - a.start) || (a.end - b.end))[0];
      if (!inner) {
        if (/^\/\*|^\*/.test(row)) continue;
        return `${path}:${n}: ${row.slice(0, 50)}`;
      }
      // A module's declaration: its own file's change says what changed.
      if (inner.kind === "mod") continue;
      // An import: what it names changes only where a changed line uses it.
      if (inner.kind === "use") continue;
      if (inner.kind === "impl") {
        // Its header or a line between its methods (an associated const or type): its type's.
        if (inner.name) seeds.add(inner.name);
        else return `${path}:${n}: ${row.slice(0, 50)}`;
        continue;
      }
      if (!inner.name) return `${path}:${n}: ${row.slice(0, 50)}`;
      if (inner.kind === "fn" && inner.js) seeds.add(`js:${inner.js}`);
      seeds.add(inner.kind === "fn" && inner.owner && COMMON.has(inner.name) ? inner.owner : inner.name);
    }
    return null;
  };
  const all = side(before, lines.old) ?? side(after, lines.new);
  if (all) return { all };
  return { exports: follow(seeds, crate) };
}

/** From changed names, every item that names one, to the exports; their JavaScript names. */
export function follow(seeds: Set<string>, crate: Source[]): Set<string> {
  const exports = new Set<string>();
  const pool = crate.flatMap((source) => items(source.text).filter((i) => !i.test && i.kind !== "mod" && i.kind !== "impl" && i.kind !== "use"));
  const seen = new Set<string>();
  const queue = [...seeds];
  while (queue.length) {
    const name = queue.pop()!;
    if (name.startsWith("js:")) {
      exports.add(name.slice(3));
      continue;
    }
    if (seen.has(name)) continue;
    seen.add(name);
    const word = new RegExp(`(?<![\\w$])${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?![\\w$])`);
    for (const item of pool) {
      if (!item.name || !word.test(item.text.slice(item.kind === "fn" || item.kind === "type" ? item.text.indexOf(item.name) + item.name.length : 0))) continue;
      if (item.js) exports.add(item.js);
      const next = item.kind === "fn" && item.owner && COMMON.has(item.name) ? item.owner : item.name;
      if (!seen.has(next)) queue.push(next);
      // A method of an exported class is reached through the class.
      if (item.owner) {
        const cls = pool.find((i) => i.kind === "type" && i.name === item.owner);
        if (cls && !seen.has(cls.name)) queue.push(cls.name);
      }
    }
  }
  return exports;
}
