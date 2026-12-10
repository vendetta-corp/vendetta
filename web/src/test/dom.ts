// What every DOM test (`*.test.tsx`) shares, run before each file: IndexedDB, the browser
// APIs happy-dom lacks, and a mock endpoint of the file's own (`mock/server.ts --port 0`), so
// tests run the app against the same scripted server as the e2e specs, without a browser.
import "fake-indexeddb/auto";
// A failed query prints this much of the page.
process.env.DEBUG_PRINT_LIMIT ??= "1500";
import "@testing-library/jest-dom/vitest";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { afterAll, afterEach } from "vitest";
import { cleanup, configure } from "@testing-library/react";

// As Playwright's expect: a wait gives up after 5 s.
configure({ asyncUtilTimeout: 5000 });

const mock = spawn("bun", ["mock/server.ts", "--port", "0"], { env: { ...process.env, MOCK_QUIET: "1" }, stdio: ["ignore", "pipe", "inherit"] });
const port = await new Promise<number>((resolve, reject) => {
  const lines = createInterface({ input: mock.stdout! });
  mock.once("exit", (code) => reject(new Error(`mock exited with ${code}`)));
  lines.on("line", (line) => {
    const found = /ws:\/\/127\.0\.0\.1:(\d+)\/v1/.exec(line);
    if (found) resolve(Number(found[1]));
  });
});
/** The file's mock endpoint, as the page's own origin: relative fetches (media, pins) reach it. */
export const MOCK = `http://127.0.0.1:${port}`;
(globalThis as { happyDOM?: { setURL(url: string): void } }).happyDOM?.setURL(`${MOCK}/`);
afterAll(() => void mock.kill());
process.once("exit", () => mock.kill());

// The kit's WebAssembly is fetched beside its module, from the page's origin: from the file here.
const wasm = readFileSync("src/kit/wasm/kit_bg.wasm");
// happy-dom's Response is not the one WebAssembly streams from: the kit reads its bytes instead.
(WebAssembly as { instantiateStreaming?: unknown }).instantiateStreaming = undefined;
const fetchNet = globalThis.fetch;
globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) =>
  String(input instanceof Request ? input.url : input).endsWith("/kit/wasm/kit_bg.wasm")
    ? Promise.resolve(new Response(wasm, { headers: { "content-type": "application/wasm" } }))
    : fetchNet(input, init)) as typeof fetch;
afterEach(() => cleanup());

// happy-dom has no layout: what the app asks of it answers as an empty page would.
const proto = globalThis.HTMLElement?.prototype as unknown as Record<string, unknown> | undefined;
if (proto && !("scrollIntoView" in proto)) proto.scrollIntoView = () => {};
globalThis.matchMedia ??= ((query: string) => ({ matches: false, media: query, onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false })) as typeof matchMedia;

// The rich composer edits through the editing commands happy-dom lacks: insertion at the
// caret, as a browser does, and no formatting on.
const doc = document as unknown as Record<string, unknown>;
doc.queryCommandState ??= () => false;
doc.execCommand ??= (command: string, _ui?: boolean, value = "") => {
  const selection = getSelection();
  if (!selection?.rangeCount || (command !== "insertText" && command !== "insertHTML")) return false;
  const range = selection.getRangeAt(0);
  range.deleteContents();
  const template = document.createElement("template");
  if (command === "insertHTML") template.innerHTML = value;
  else template.content.append(value);
  const last = template.content.lastChild;
  range.insertNode(template.content);
  if (last) range.setStartAfter(last);
  range.collapse(true);
  selection.removeAllRanges();
  selection.addRange(range);
  const target = range.startContainer instanceof Element ? range.startContainer : range.startContainer.parentElement;
  target?.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: command, data: command === "insertText" ? value : null }));
  return true;
};

// Escape cancels the top modal dialog, as a browser's does: a `cancel` event, then closing it
// unless that was prevented.
window.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || event.defaultPrevented) return;
  const dialog = [...document.querySelectorAll("dialog")].filter((el) => el.open).at(-1);
  if (dialog && dialog.dispatchEvent(new Event("cancel", { cancelable: true }))) dialog.close();
});

// A selection moves by a character, as the rich composer's mention picker extends it back over what was typed.
const selectionProto = globalThis.Selection?.prototype as unknown as Record<string, unknown> | undefined;
if (selectionProto && !("modify" in selectionProto)) {
  selectionProto.modify = function (this: Selection, alter: string, direction: string, granularity: string) {
    if (granularity !== "character" || !this.focusNode) return;
    const back = direction === "backward" || direction === "left";
    let node: Node = this.focusNode;
    let offset = this.focusOffset;
    if (node.nodeType !== Node.TEXT_NODE) {
      // Into the text beside the caret.
      const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
      const texts: Text[] = [];
      while (walker.nextNode()) texts.push(walker.currentNode as Text);
      const before = texts.filter((t) => node.childNodes[offset] ? t.compareDocumentPosition(node.childNodes[offset]) & Node.DOCUMENT_POSITION_FOLLOWING : true);
      const at = back ? before.at(-1) : texts[before.length];
      if (!at) return;
      node = at;
      offset = back ? at.data.length : 0;
    }
    offset = Math.max(0, Math.min((node as Text).data.length, offset + (back ? -1 : 1)));
    if (alter === "extend") this.extend(node, offset);
    else this.collapse(node, offset);
  };
}

// The fake IndexedDB copies what it keeps with Node's structuredClone, which turns happy-dom's
// Blobs into plain objects: a Blob, which never changes, is kept as itself, as a browser's copy reads the same.
const cloneNode = globalThis.structuredClone;
const holdsBlob = (value: unknown, seen = new Set<unknown>()): boolean => {
  if (value instanceof Blob) return true;
  if (!value || typeof value !== "object" || seen.has(value)) return false;
  seen.add(value);
  return Object.values(value).some((v) => holdsBlob(v, seen));
};
const cloneKeepingBlobs = (value: unknown): unknown => {
  if (value instanceof Blob) return value;
  if (Array.isArray(value)) return value.map(cloneKeepingBlobs);
  if (value && typeof value === "object" && [Object.prototype, null].includes(Object.getPrototypeOf(value))) return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, cloneKeepingBlobs(v)]));
  return cloneNode(value);
};
globalThis.structuredClone = ((value: unknown, options?: StructuredSerializeOptions) => (holdsBlob(value) ? cloneKeepingBlobs(value) : cloneNode(value, options))) as typeof structuredClone;
