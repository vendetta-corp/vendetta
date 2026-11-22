// Command mode: an open line to the Master. What its replies' agent lines are,
// what of a reply is read aloud, and the device's `command` state.
import type { Message } from "../kit/models";

const BARE = /^vendetta:\/\/conversation\/([0-9a-f]{32})$/i;
const LABELLED = /^\[([^\]\n]+)\]\(vendetta:\/\/conversation\/([0-9a-f]{32})\)$/i;
const ITEM = /^(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/;

/** The conversation a paragraph or list item names when its whole content is one link to it, with no reply anchor. */
export function agentLine(text: string): string | undefined {
  const line = text.trim();
  const bare = BARE.exec(line);
  if (bare) return bare[1].toLowerCase();
  const labelled = LABELLED.exec(line);
  return labelled ? labelled[2].toLowerCase() : undefined;
}

/** An agent line's own link text, when it is `[text](vendetta://conversation/…)`. */
export function agentLineLabel(text: string): string | undefined {
  return LABELLED.exec(text.trim())?.[1].trim() || undefined;
}

/** How speech may read an agent line, as a sentence: a link as its text; a bare address as itself or as "link". */
function spokenLine(line: string): string[] {
  const labelled = LABELLED.exec(line);
  const texts = labelled ? [labelled[1].replace(/[*_`~]/g, "").replace(/\s+/g, " ").trim()] : [line, "link"];
  return texts.map((text) => (/[.!?:;…]$/.test(text) ? text : `${text}.`));
}

/** The agent lines of a reply's Markdown, as written: each paragraph or list item that is one. */
export function agentLines(markdown: string): string[] {
  const lines: string[] = [];
  const paragraphs = markdown.replace(/\u2029/g, "\n\n").split(/\n\s*\n/);
  for (const paragraph of paragraphs) {
    const rows = paragraph.split("\n").map((l) => l.trim()).filter(Boolean);
    if (rows.length === 1 && agentLine(rows[0])) lines.push(rows[0]);
    else for (const row of rows) {
      const item = ITEM.exec(row);
      if (item && agentLine(row.slice(item[0].length))) lines.push(row.slice(item[0].length).trim());
    }
  }
  return lines;
}

/** What of a reply is read aloud: its speakable text without its agent lines, which show as rows. */
export function withoutAgentLines(markdown: string, spoken: string): string {
  let out = ` ${spoken} `;
  for (const line of agentLines(markdown)) {
    for (const form of spokenLine(line)) {
      const sentence = ` ${form} `;
      const at = out.indexOf(sentence);
      if (at < 0) continue;
      out = out.slice(0, at) + " " + out.slice(at + sentence.length);
      break;
    }
  }
  return out.replace(/\s+/g, " ").trim();
}

/** A message's Markdown: its text, or a running turn's responses. */
export function markdownOf(message: Message): string {
  return message.responses?.length ? message.responses.join("\n\n") : message.text;
}

/** The `command` request this device sends: on, and the agent open beside the Master. */
export function commandFrame(on: boolean, lookingAt?: string): Record<string, unknown> {
  return on && lookingAt ? { type: "command", on, looking_at: lookingAt } : { type: "command", on };
}

/** Two tones a fifth apart, short and soft: something arrived that the owner did not ask for. */
export async function earcon(): Promise<void> {
  if (typeof AudioContext === "undefined") return;
  const context = new AudioContext();
  try {
    if (context.state === "suspended") await context.resume().catch(() => {});
    const gain = context.createGain();
    gain.connect(context.destination);
    const at = context.currentTime;
    gain.gain.setValueAtTime(0.0001, at);
    gain.gain.exponentialRampToValueAtTime(0.12, at + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, at + 0.32);
    for (const [frequency, start] of [
      [660, 0],
      [990, 0.12],
    ] as const) {
      const tone = context.createOscillator();
      tone.frequency.value = frequency;
      tone.connect(gain);
      tone.start(at + start);
      tone.stop(at + start + 0.2);
    }
    await new Promise((resolve) => setTimeout(resolve, 380));
  } finally {
    void context.close().catch(() => {});
  }
}
