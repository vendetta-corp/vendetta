// Writes fixtures/kit/chat_menu.json: the chat menu web's chatMenu lists for
// each case, which the kit's Rust chat_menu tests read too, so the two orders
// cannot drift. Run `bun scripts/chat-menu-fixture.ts` after changing either.
import { writeFileSync } from "node:fs";
import { chatMenu } from "../src/kit/chatMenu";

const FLAGS = ["window", "interrupt", "unread", "master", "live", "member", "manager", "voice", "declared", "startable", "simple", "working", "starting", "unreachable"] as const;
type Flag = (typeof FLAGS)[number];
type Case = Record<Flag, boolean> & { shared: "linked" | "unreachable" | null };

const base = (): Case => ({ ...Object.fromEntries(FLAGS.map((f) => [f, false])), live: true, voice: true, shared: null }) as Case;
const cases: Case[] = [];
for (const shared of [null, "linked", "unreachable"] as const) {
  for (let a = 0; a < FLAGS.length; a++) {
    for (let b = a; b < FLAGS.length; b++) {
      const c = base();
      c.shared = shared;
      c[FLAGS[a]] = !c[FLAGS[a]];
      if (b !== a) c[FLAGS[b]] = !c[FLAGS[b]];
      cases.push(c);
    }
  }
}
const out = cases.map((options) => {
  const { shared, ...flags } = options;
  const actions = chatMenu({ ...flags, ...(shared ? { shared: { by: "Ana", state: shared } } : {}) });
  return { options, actions };
});
const path = new URL("../../fixtures/kit/chat_menu.json", import.meta.url);
const note = JSON.stringify("Written by web/scripts/chat-menu-fixture.ts; the web and the kit's Rust chat_menu both test against it.");
writeFileSync(path, `{"note": ${note}, "cases": [\n${out.map((c) => JSON.stringify(c)).join(",\n")}\n]}\n`);
console.log(`chat_menu.json: ${out.length} cases`);
