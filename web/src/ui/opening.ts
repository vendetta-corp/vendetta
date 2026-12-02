// How much of a chat lays out at once as it opens.
import type { Message } from "../kit/models";

/** A chat opens on its newest messages holding about this much text, two screens of
 * long replies, and lays out the rest of its first page this much at a time after:
 * laying out a page of long Markdown replies at once held it back from showing. */
export const OPENING_TEXT = 3000;
export const GROWING_TEXT = 8000;

/** How many messages, back from the `from`th newest, hold about `text` of text; at least two. */
export function filling(list: readonly Message[], from: number, text: number): number {
  let total = 0;
  let count = 0;
  for (let i = list.length - 1 - from; i >= 0 && total < text; i--) {
    total += Math.max(list[i].text.length, 200);
    count++;
  }
  return Math.max(count, 2);
}
