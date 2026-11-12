import { describe, expect, test } from "vitest";
import { type ClipboardLike, dataImages, readPaste } from "./clipboard";

const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function clip({ items = [], files = [], text = "", html = "" }: { items?: File[]; files?: File[]; text?: string; html?: string }): ClipboardLike {
  const strings = [text && "text/plain", html && "text/html"].filter((t): t is string => !!t).map((type) => ({ kind: "string", type, getAsFile: () => null }));
  return {
    items: [...items.map((f) => ({ kind: "file", type: f.type, getAsFile: (): File | null => f })), ...strings],
    files,
    getData: (format) => (format === "text/plain" ? text : format === "text/html" ? html : ""),
  };
}

describe("a paste", () => {
  test("of a screenshot in items alone attaches it, named by its type", () => {
    const shot = new File([PNG], "", { type: "image/png" });
    const pasted = readPaste(clip({ items: [shot] }));
    expect(pasted.files).toHaveLength(1);
    expect(pasted.files[0].name).toBe("pasted-1.png");
    expect(pasted.files[0].type).toBe("image/png");
    expect(pasted.text).toBe(false);
  });

  test("listing the same files in items and files attaches each once", () => {
    const a = new File([PNG], "a.png", { type: "image/png" });
    const b = new File([PNG], "b.jpg", { type: "image/jpeg" });
    const pasted = readPaste(clip({ items: [a, b], files: [a, b] }));
    expect(pasted.files.map((f) => f.name)).toEqual(["a.png", "b.jpg"]);
  });

  test("with files only in the file list, as Safari can give, still attaches them", () => {
    const a = new File([PNG], "image.png", { type: "image/png" });
    expect(readPaste(clip({ files: [a] })).files).toEqual([a]);
  });

  test("of text and an image attaches the image and leaves the text to the field", () => {
    const a = new File([PNG], "chart.png", { type: "image/png" });
    const pasted = readPaste(clip({ items: [a], text: "Revenue by month" }));
    expect(pasted.files).toEqual([a]);
    expect(pasted.text).toBe(true);
  });

  test("of a file manager's copy does not also paste the files' paths", () => {
    const a = new File([PNG], "my shot.png", { type: "image/png" });
    expect(readPaste(clip({ files: [a], text: "file:///home/me/my%20shot.png" })).text).toBe(false);
    expect(readPaste(clip({ files: [a], text: "/home/me/my shot.png" })).text).toBe(false);
  });

  test("of plain text attaches nothing", () => {
    expect(readPaste(clip({ text: "hello" }))).toEqual({ files: [], text: true });
  });

  test("of an image copied from a page with its bytes in the HTML attaches it", () => {
    const html = `<meta charset="utf-8"><img src="data:image/png;base64,${btoa(String.fromCharCode(...PNG))}" alt="x">`;
    const pasted = readPaste(clip({ html }));
    expect(pasted.files).toHaveLength(1);
    expect(pasted.files[0].type).toBe("image/png");
    expect(pasted.files[0].size).toBe(PNG.length);
    expect(pasted.text).toBe(false);
  });

  test("of a page's HTML with only remote images attaches nothing", () => {
    expect(dataImages(`<img src="https://example.com/a.png"><p>hi</p>`)).toEqual([]);
    expect(readPaste(clip({ html: `<img src="https://example.com/a.png">`, text: "hi" }))).toEqual({ files: [], text: true });
  });

  test("of a non-image file passes it on, for the attach path to judge", () => {
    const doc = new File(["%PDF"], "notes.pdf", { type: "application/pdf" });
    expect(readPaste(clip({ files: [doc] })).files).toEqual([doc]);
  });
});
