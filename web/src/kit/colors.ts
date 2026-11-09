// Colour that means something in the lists: each project's board colour, and
// each manager's own, the same on every device (COLOR-DECISIONS.md).
import { PROJECT_COLORS, type Canvas } from "./canvas";
import type { HistoryEntry } from "./support";

/** FNV-1a 32-bit of the text's UTF-8 bytes. */
export function fnv1a32(text: string): number {
  let h = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(text)) {
    h ^= byte;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/** The palette index a hash picks, moved on by one when it is the project's own colour. */
export function managerIndex(hash: number, project?: number): number {
  const i = hash % PROJECT_COLORS;
  return project === i ? (i + 1) % PROJECT_COLORS : i;
}

/** A manager's colour index, from its conversation key, apart from its project's colour when that is known. */
export function managerColor(conversationKey: string, project?: number): number {
  return managerIndex(fnv1a32(conversationKey), project);
}

/** Each project's board colour, by the name the lists give it; only projects with a frame on the board. */
export function boardColors(canvas?: Canvas): Map<string, number> {
  return new Map((canvas?.frames ?? []).map((f) => [f.project, f.color]));
}

/** Each chat's conversation key, from what the client already holds: the board's windows, then history. */
export function conversationKeys(canvas?: Canvas, history?: HistoryEntry[]): Map<string, string> {
  const keys = new Map<string, string>();
  for (const w of canvas?.windows ?? []) if (w.topic && w.conversation_key) keys.set(w.topic, w.conversation_key);
  for (const e of history ?? []) if (e.topic && e.conversationKey && !keys.has(e.topic)) keys.set(e.topic, e.conversationKey);
  return keys;
}
