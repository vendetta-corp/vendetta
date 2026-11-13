// What a paste carries for the composer: files to attach, and whether its text still goes into the field.

/** The parts of a DataTransfer a paste is read from, so tests can give plain objects. */
export interface ClipboardLike {
  readonly items?: ArrayLike<{ readonly kind: string; readonly type: string; getAsFile(): File | null }> | null;
  readonly files?: ArrayLike<File> | null;
  getData(format: string): string;
}

export interface Pasted {
  /** Files to attach, as picking them would. */
  files: File[];
  /** The paste has text the field takes as usual; when false, attaching is all it does. */
  text: boolean;
}

const EXTENSIONS: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/webp": "webp", "image/gif": "gif", "image/heic": "heic", "image/heif": "heif", "image/bmp": "bmp", "image/tiff": "tiff" };

/** A screenshot or copied picture often comes unnamed: give it one by its type. */
function named(file: File, index: number): File {
  if (file.name) return file;
  const ext = EXTENSIONS[file.type] ?? file.type.split("/")[1] ?? "bin";
  return new File([file], `pasted-${index + 1}.${ext}`, { type: file.type, lastModified: file.lastModified });
}

/** Images in copied HTML that carry their bytes (`data:` sources); remote ones stay unread. */
export function dataImages(html: string): File[] {
  const out: File[] = [];
  for (const [, src] of html.matchAll(/<img\b[^>]*?\bsrc\s*=\s*["']?(data:image\/[^"'\s>]+)/gi)) {
    const m = /^data:(image\/[\w.+-]+);base64,([A-Za-z0-9+/=]+)$/i.exec(src.replace(/&#x2B;|&#43;/gi, "+"));
    if (!m) continue;
    try {
      const bin = atob(m[2]);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      out.push(new File([bytes], "", { type: m[1].toLowerCase() }));
    } catch {
      // Not base64 after all: nothing to attach from it.
    }
  }
  return out;
}

/** Text that only names the pasted files, as a file manager's copy puts beside them. */
function namesFiles(text: string, files: File[]): boolean {
  const lines = text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  if (!lines.length) return true;
  const names = new Set(files.map((f) => f.name));
  return lines.every((line) => {
    const path = decodeURIComponent(line.replace(/^file:\/\//, ""));
    return names.has(path.split(/[\\/]/).pop() ?? path);
  });
}

/**
 * Reads a paste: the files in its items and its file list (whichever lists more, since
 * browsers fill one, the other, or both with the same files), else images whose bytes
 * the copied HTML carries. Must run inside the paste event, before the data goes away.
 */
export function readPaste(data: ClipboardLike): Pasted {
  const fromItems: File[] = [];
  for (const item of Array.from(data.items ?? [])) {
    if (item.kind !== "file") continue;
    const file = item.getAsFile();
    if (file) fromItems.push(file);
  }
  const fromFiles = Array.from(data.files ?? []);
  let files = fromFiles.length > fromItems.length ? fromFiles : fromItems;
  const plain = data.getData("text/plain");
  if (!files.length) {
    const html = data.getData("text/html");
    if (html) files = dataImages(html);
  }
  files = files.map(named);
  return { files, text: !!plain.trim() && !(files.length && namesFiles(plain, files)) };
}

/** Whether a paste at `target` belongs to the composer whose field is `field`, rather than to an input, a dialog, or another view. */
export function pasteReaches(target: EventTarget | null, field: HTMLElement, doc: Document = document): boolean {
  // The field is rich text: a paste lands on whichever of its nodes holds the caret.
  if (target === field || (target instanceof Node && field.contains(target))) return true;
  if (doc.querySelector("dialog[open], [aria-modal='true']")) return false;
  const scope = field.closest("main.chat, .canvas-prompt");
  if (!scope) return false;
  // Focus nowhere in particular, as after tapping the conversation, is the chat's when one is open.
  if (target === doc.body || target === doc.documentElement || target === doc) return scope.matches("main.chat");
  if (!(target instanceof Element) || !scope.contains(target)) return false;
  return !target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])");
}
