// What a reply sounds like read aloud, derived when it is read: its prose only.
// Code, tables, quotes, and tool lines are left out; links read as their text
// and bare addresses as "link"; each heading, paragraph, and list item ends as
// a sentence. The server's narration reads the same way; fixtures/speakable.json
// holds cases it derived.

export function speakable(markdown: string): string {
  const sentences: string[] = [];
  let current: string[] = [];
  /** Skipped until a blank line: quotes, tables, and HTML blocks. */
  let skipping = false;
  let fence: string | undefined;
  const flush = () => {
    const text = inline(current.join(" ")).split(/\s+/).filter(Boolean).join(" ");
    current = [];
    // Tool calls render as their own `⏺ Tool(…)` lines.
    if (!text || text.startsWith("⏺")) return;
    sentences.push(/[.!?:;…]$/.test(text) ? text : `${text}.`);
  };
  for (const raw of markdown.replaceAll(" ", "\n\n").split("\n")) {
    const line = raw.trim();
    if (fence) {
      if (line.startsWith(fence.repeat(3))) fence = undefined;
      continue;
    }
    if (line.startsWith("```") || line.startsWith("~~~")) {
      flush();
      fence = line[0];
      continue;
    }
    if (!line) {
      flush();
      skipping = false;
      continue;
    }
    if (skipping) continue;
    if (line.startsWith(">") || line.startsWith("|") || /^(<!--|<\/?[A-Za-z][A-Za-z0-9-]*([\s>/]|$))/.test(line)) {
      flush();
      skipping = true;
      continue;
    }
    if (/^([-*_])( *\1){2,}$/.test(line) || /^=+$/.test(line)) {
      // A rule, or a setext underline ending the paragraph above it.
      flush();
      continue;
    }
    const heading = /^#{1,6}(\s+|$)/.exec(line);
    if (heading) {
      flush();
      current = [line.slice(heading[0].length).replace(/\s+#+$/, "")];
      flush();
      continue;
    }
    const item = /^([-*+]|\d{1,9}[.)])\s+(\[[ xX]\]\s+)?/.exec(line);
    if (item) {
      flush();
      current = [line.slice(item[0].length)];
      continue;
    }
    current.push(line);
  }
  flush();
  return sentences.join(" ");
}

/** A paragraph's words as they sound: markup gone, addresses as "link". */
function inline(input: string): string {
  // Escaped characters are literal: hold them out of the markup below.
  const held: string[] = [];
  let text = input.replace(/\\([!-/:-@[-`{-~])/g, (_, char: string) => `${held.push(char) - 1}`);
  text = text.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1");
  text = text.replace(/<(https?:\/\/[^>\s]+)>/g, "$1");
  text = text.replace(/`+([^`]*)`+/g, "$1");
  for (const marker of ["***", "**", "__", "~~"]) text = text.replaceAll(marker, "");
  text = text.replace(/\*(\S(?:[^*]*\S)?)\*/g, "$1");
  text = text.replace(/(^|[^A-Za-z0-9_])_([^_]+)_(?![A-Za-z0-9])/g, "$1$2");
  text = text
    .split(" ")
    .map((word) => (word.startsWith("http://") || word.startsWith("https://") ? "link" : word))
    .join(" ");
  return text.replace(/(\d+)/g, (_, index: string) => held[Number(index)]);
}
