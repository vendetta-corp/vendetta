// What e2e/markdown-perf.spec.ts times, loaded into the page with the app's own React and kit; the app never imports it.
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { Markdown } from "./Markdown";

/** Milliseconds for each update of `reply` as it grows, on average, and for 60 of it at once. */
export function measure(reply: string) {
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  const draw = (texts: string[]) => {
    const start = performance.now();
    flushSync(() => root.render(texts.map((text, index) => <Markdown key={index} text={text} />)));
    return performance.now() - start;
  };
  const cuts: string[] = [];
  for (let end = 24; end < reply.length; end += 72) cuts.push(reply.slice(0, end));
  // Each round's texts are new, so nothing comes from a cache; the first warms the page up.
  const rounds = [1, 2, 3, 4].map((round) => cuts.reduce((sum, text) => sum + draw([text + "\u200b".repeat(round)]), 0) / cuts.length);
  const opened = [1, 2, 3, 4, 5].map((round) => {
    draw([]);
    return draw(Array.from({ length: 60 }, (_, index) => `Message ${index} of ${round}\n\n${reply}`));
  });
  root.unmount();
  const middle = (all: number[]) => all.sort((a, b) => a - b)[Math.floor(all.length / 2)];
  return { update: middle(rounds.slice(1)), open60: middle(opened) };
}
