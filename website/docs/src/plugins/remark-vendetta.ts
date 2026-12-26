// What Markdown pages can use beyond plain Markdown (docs/WRITING.md):
// code blocks with a Copy button and a file name, `console` blocks with unselectable
// prompts and muted output, and the directives ::clip, ::still, :::path, ::::tabs, :kbd, :term.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { toString } from "mdast-util-to-string";
import { SKIP, visit } from "unist-util-visit";
import { MEDIA_BASE } from "../consts";

type Node = {
  type: string;
  name?: string;
  value?: string;
  lang?: string | null;
  meta?: string | null;
  depth?: number;
  attributes?: Record<string, string | null | undefined> | null;
  data?: Record<string, unknown>;
  children?: Node[];
};

type Manifest = {
  slug: string;
  kind: "clip" | "film" | "still";
  src: string;
  srcLight?: string;
  poster?: string;
  width?: number;
  height?: number;
  alt?: string;
  frame?: "phone" | "browser" | "terminal" | "none";
  surface?: string;
};

/** Left in the page where a slug has no manifest; the build lists them when it ends. */
export const MISSING_MEDIA = "missing media: ";

// MEDIA_MANIFESTS names another folder of manifests, for previews.
const manifests = process.env.MEDIA_MANIFESTS
  ? `${process.env.MEDIA_MANIFESTS.replace(/\/$/, "")}/`
  : fileURLToPath(new URL("../../../media/manifest/", import.meta.url));
const SHELLS = new Set(["sh", "bash", "shell", "zsh", "fish"]);

const esc = (text: string) =>
  text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const html = (value: string): Node => ({ type: "html", value });
const el = (tag: string, props: Record<string, unknown>, children: Node[]): Node => ({
  type: "vendetta",
  data: { hName: tag, hProperties: props },
  children,
});

/** A command-and-output block: prompts can't be selected, output is muted, Copy takes the commands. */
function consoleBlock(source: string): { markup: string; copy: string } {
  const commands: string[] = [];
  let continued = false;
  const lines = source.split("\n").map((line) => {
    if (line.startsWith("$ ")) {
      const command = line.slice(2);
      commands.push(command);
      continued = command.endsWith("\\");
      return `<span class="vt-prompt">$ </span><span class="vt-cmd">${esc(command)}</span>`;
    }
    if (continued) {
      commands.push(line);
      continued = line.endsWith("\\");
      return `<span class="vt-cmd">${esc(line)}</span>`;
    }
    return `<span class="vt-out">${esc(line)}</span>`;
  });
  return {
    markup: `<pre class="vt-console" tabindex="0" dir="ltr"><code>${lines.join("\n")}</code></pre>`,
    copy: commands.join("\n"),
  };
}

function codeFigure(node: Node): Node {
  const lang = node.lang ?? "";
  const title = /title="([^"]+)"/.exec(node.meta ?? "")?.[1];
  const source = node.value ?? "";
  const isConsole = lang === "console" || (SHELLS.has(lang) && /^\$ /m.test(source));
  const children: Node[] = [];
  if (title) children.push(html(`<figcaption class="vt-code-title">${esc(title)}</figcaption>`));
  let copy = "";
  if (isConsole) {
    const block = consoleBlock(source);
    copy = ` data-copy="${esc(block.copy)}"`;
    children.push(html(block.markup));
  } else {
    children.push(node);
  }
  children.push(html(`<button class="vt-copy" type="button"${copy}>Copy</button>`));
  return el("figure", { class: "vt-code" }, children);
}

function readManifest(slug: string): Manifest | undefined {
  if (!/^[a-z0-9-]+$/.test(slug)) return undefined;
  const path = `${manifests}${slug}.json`;
  if (!existsSync(path)) return undefined;
  try {
    return JSON.parse(readFileSync(path, "utf8")) as Manifest;
  } catch {
    return undefined;
  }
}

const mediaUrl = (path: string) => (/^https?:/.test(path) ? path : `${MEDIA_BASE}${path}`);

/** A clip, film, or still by media slug. Only a comment when the slug has no manifest. */
function media(slug: string, caption: string | undefined): Node {
  const manifest = readManifest(slug);
  if (!manifest) return html(`<!-- ${MISSING_MEDIA}${slug.replace(/[^a-z0-9-]/g, "")} -->`);
  const size =
    manifest.width && manifest.height ? ` width="${manifest.width}" height="${manifest.height}"` : "";
  const alt = esc(manifest.alt ?? "");
  let body: string;
  if (manifest.kind === "still") {
    const dark = `<img src="${esc(mediaUrl(manifest.src))}" alt="${alt}"${size} loading="lazy" decoding="async"`;
    body = manifest.srcLight
      ? `${dark} class="vt-on-dark"><img src="${esc(mediaUrl(manifest.srcLight))}" alt="${alt}"${size} loading="lazy" decoding="async" class="vt-on-light">`
      : `${dark}>`;
  } else {
    const poster = manifest.poster ? ` poster="${esc(mediaUrl(manifest.poster))}"` : "";
    // A film has sound and is started by the reader; a clip loops silently while in view.
    const play = manifest.kind === "film" ? " controls" : " muted loop data-vt-clip";
    body = `<video src="${esc(mediaUrl(manifest.src))}"${poster}${size} playsinline preload="none" aria-label="${alt}"${play}></video>`;
  }
  const frame = manifest.frame ?? "none";
  const bar = frame === "browser" || frame === "terminal" ? `<span class="vt-frame-bar" aria-hidden="true"></span>` : "";
  const text = caption ? `<figcaption>${esc(caption)}</figcaption>` : "";
  return html(
    `<figure class="vt-media vt-media-${manifest.kind} vt-frame-${frame}${manifest.surface === "iphone" ? " vt-iphone" : ""}"><div class="vt-frame">${bar}${body}</div>${text}</figure>`,
  );
}

/** :::path — each heading inside starts a stage on the line. Nothing is numbered. */
function path(node: Node): Node {
  const children = node.children ?? [];
  const depths = children.filter((child) => child.type === "heading").map((child) => child.depth ?? 6);
  if (depths.length === 0) return el("div", { class: "vt-path" }, [el("div", { class: "vt-stage" }, children)]);
  const depth = Math.min(...depths);
  const before: Node[] = [];
  const stages: Node[][] = [];
  for (const child of children) {
    if (child.type === "heading" && child.depth === depth) stages.push([child]);
    else if (stages.length === 0) before.push(child);
    else stages[stages.length - 1]!.push(child);
  }
  const line = el(
    "div",
    { class: "vt-path" },
    stages.map((stage) => el("div", { class: "vt-stage" }, stage)),
  );
  return before.length > 0 ? el("div", {}, [...before, line]) : line;
}

/** The text in a directive's square brackets, removed from its children. */
function takeLabel(node: Node): string | undefined {
  const first = node.children?.[0];
  if (first?.type === "paragraph" && first.data?.directiveLabel) {
    node.children!.shift();
    return toString(first as never);
  }
  return undefined;
}

let tabsSeen = 0;

/** ::::tabs with :::tab[Label] inside. Readers' choices are remembered by label. */
function tabs(node: Node): Node {
  const group = `vt-tabs-${++tabsSeen}`;
  const panels = (node.children ?? []).filter(
    (child) => child.type === "containerDirective" && child.name === "tab",
  );
  const labels = panels.map((panel) => {
    const label = takeLabel(panel) ?? panel.attributes?.label;
    if (!label) throw new Error("a :::tab without a [label]");
    return label;
  });
  const buttons = labels
    .map(
      (label, index) =>
        `<button type="button" role="tab" id="${group}-t${index}" aria-controls="${group}-p${index}" aria-selected="${index === 0}" tabindex="${index === 0 ? 0 : -1}">${esc(label)}</button>`,
    )
    .join("");
  return el("div", { class: "vt-tabs", "data-vt-tabs": "" }, [
    html(`<div class="vt-tablist" role="tablist">${buttons}</div>`),
    ...panels.map((panel, index) =>
      el(
        "div",
        {
          class: "vt-tabpanel",
          role: "tabpanel",
          id: `${group}-p${index}`,
          "aria-labelledby": `${group}-t${index}`,
          "data-label": labels[index],
          hidden: index !== 0,
        },
        panel.children ?? [],
      ),
    ),
  ]);
}

const termId = (text: string) =>
  text
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9 -]/g, "")
    .replace(/ /g, "-");

const glossaryFile = fileURLToPath(new URL("../content/docs/start/glossary.md", import.meta.url));

/** Each glossary entry's term and first sentence, by anchor, for the card a :term shows. */
function glossaryEntries(): Map<string, { term: string; line: string }> {
  const entries = new Map<string, { term: string; line: string }>();
  if (!existsSync(glossaryFile)) return entries;
  for (const block of readFileSync(glossaryFile, "utf8").split(/\n\s*\n/)) {
    const entry = /^\*\*(.+?)\.?\*\*\s*([\s\S]+)$/.exec(block.trim());
    if (!entry) continue;
    const plain = entry[2]!
      .replace(/\s*\n\s*/g, " ")
      .replace(/:[a-z]+\[([^\]]+)\](\{[^}]*\})?/g, "$1")
      .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
      .replace(/[*_`]/g, "");
    const sentences = plain.split(/(?<=[.!?])\s+(?=[A-Z[("])/);
    // A first sentence too short to explain the term takes the next one with it.
    const line =
      sentences[0]!.length < 60 && sentences[1] && sentences[0]!.length + sentences[1].length < 170
        ? `${sentences[0]} ${sentences[1]}`
        : sentences[0]!;
    entries.set(termId(entry[1]!), { term: entry[1]!, line });
  }
  return entries;
}

const glossaryTerms = glossaryEntries();

export function remarkVendetta() {
  return (tree: Node, file: { path?: string }) => {
    const glossary = /start\/glossary\.mdx?$/.test(file?.path ?? "");
    let termsSeen = 0;
    visit(tree as never, (raw: unknown, index: number | undefined, parentRaw: unknown) => {
      const node = raw as Node;
      const parent = parentRaw as Node | undefined;
      if (!parent?.children || index === undefined) return;

      if (node.type === "code") {
        parent.children[index] = codeFigure(node);
        return [SKIP, index + 1];
      }

      // In the glossary, a paragraph that opens with a bold term is that term's anchor (:term links to it).
      if (glossary && node.type === "paragraph" && node.children?.[0]?.type === "strong" && !node.data) {
        const id = termId(toString(node.children[0] as never).replace(/\.$/, ""));
        if (id) node.data = { hProperties: { id } };
      }

      // Short inline code stays on one line, but in a table it may break at its spaces; a long
      // path breaks after a slash.
      if (node.type === "inlineCode") {
        const value = node.value ?? "";
        if (value.length <= 32) node.data = { hProperties: { class: /\s/.test(value) ? "vt-nowrap vt-words" : "vt-nowrap" } };
        else if (/^[^\s/]*(\/[^\s/]*)+$/.test(value)) {
          const parts = value.split(/(?<=\/)/);
          node.data = { hChildren: parts.flatMap((part, n) => [...(n > 0 ? [{ type: "element", tagName: "wbr", properties: {}, children: [] }] : []), { type: "text", value: part }]) };
        }
        return;
      }

      // A table stands in a box of its own. Where the box is narrow a row is a block, and each
      // cell after the first says what its column is.
      if (node.type === "table") {
        if ((parent.data?.hProperties as { class?: string } | undefined)?.class?.startsWith("vt-table")) return;
        const [head, ...rows] = node.children ?? [];
        const labels = (head?.children ?? []).map((cell) => toString(cell as never));
        if (labels.length > 2) {
          for (const row of rows) {
            row.children?.slice(1).forEach((cell, n) => {
              if (cell.children?.length) cell.data = { hProperties: { "data-label": labels[n + 1] } };
            });
          }
        }
        // What a key sets stands under its type and default rather than in a fourth column.
        const settings = labels[0] === "Key" && labels[1] === "Type";
        parent.children[index] = el("div", { class: settings ? "vt-table vt-settings" : "vt-table" }, [node]);
        return [SKIP, index];
      }

      // What stands in their place is visited next, and only that: a tab gives its label once.
      if (node.type === "containerDirective" && node.name === "path") {
        parent.children[index] = path(node);
        return [SKIP, index];
      }
      if (node.type === "containerDirective" && node.name === "tabs") {
        parent.children[index] = tabs(node);
        return [SKIP, index];
      }

      if (node.type === "leafDirective" && (node.name === "clip" || node.name === "still")) {
        const label = toString(node as never).trim();
        const slug = node.attributes?.slug ?? label;
        const caption = node.attributes?.caption ?? (node.attributes?.slug ? label : "");
        parent.children[index] = media(slug ?? "", caption || undefined);
        return [SKIP, index + 1];
      }

      if (node.type === "textDirective" && node.name === "kbd") {
        const keys = toString(node as never)
          .split(/\s*\+\s*|\s+/)
          .filter(Boolean)
          .map((key) => `<kbd>${esc(key)}</kbd>`)
          .join("");
        parent.children[index] = html(`<span class="vt-keys">${keys}</span>`);
        return [SKIP, index + 1];
      }

      if (node.type === "textDirective" && node.name === "term") {
        const id = node.attributes?.id ?? termId(toString(node as never));
        const link = { hName: "a", hProperties: { class: "vt-term", href: `/start/glossary/#${id}` } as Record<string, string> };
        node.data = link;
        const entry = glossaryTerms.get(id);
        if (!entry) return;
        // The card is in the page from the build: it shows on hover and on keyboard focus.
        const card = `vt-term-${++termsSeen}`;
        link.hProperties["aria-describedby"] = card;
        parent.children[index] = el("span", { class: "vt-term-wrap" }, [
          node,
          html(
            `<span class="vt-term-card" role="tooltip" id="${card}" data-pagefind-ignore><span class="vt-term-name">${esc(entry.term)}.</span> ${esc(entry.line)}</span>`,
          ),
        ]);
        return [SKIP, index + 1];
      }
    });
  };
}
