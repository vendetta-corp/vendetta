// film-founders: "A company of agents" (the use case "a company in a file"; the file itself has no capture, so the title does not promise it). Ilya, project `northwind`.
// Starts on the overview of the company's agents and ends on it, with one more agent working (the
// ticket's) and the refund still waiting for him.
//
// Beats of plan/use-cases.md (Founder) used, in order: the team appears (the overview, then the
// chief's team as a tree); a webhook from the support inbox starts a triage run; Monday's report
// from the chief, read aloud; the growth lead's page of pricing options; the answer only the owner
// can give (the triage agent's refund question, opened from the tree and waiting on the overview).
// Left out: writing the file and trusting it (no capture of the file or the trust prompt), picking
// an option on the pricing page (its capture is a still), the Master by voice and the lock screen
// (their captures are another world's).
import { cap, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const TREE = cap("team-tree").marks!;
const HOOK = cap("webhook-run").marks!;
const LISTEN = cap("listen-web").marks!;
const tree: SlabDef = { cap: "team-tree", frame: "browser" };
const hook: SlabDef = { cap: "webhook-run", frame: "browser" };

export const founders: FilmDef = {
  slug: "film-founders",
  tone: "#ff8fbe",
  alt: "A small company's agents: the overview of a chief of staff, leads, and members, the chief's team opening as a tree, a webhook from the support inbox starting a triage run, Monday's report read aloud, a page of pricing options, a member's refund question opened from the tree, and the overview again with a new agent on the ticket and the refund waiting for the owner",
  poster: 14,
  shots: [
    // The overview, with the title; a flight to the chief's chat, where the team opens as a tree; a flight to the schedule the webhook runs.
    {
      kind: "fly",
      beats: [0, 26],
      enter: "arrive",
      exit: "whip",
      title: { say: { lines: ["A company", "of agents."], sub: ["A chief of staff", "and its leads."] }, beats: [0.5, 5] },
      land: [12, 20],
      stations: [
        { slab: { cap: "company-overview", frame: "browser" }, w: 1100, tallW: 1500, tallAim: -0.14, tallPan: 0.05, caption: { text: "One project, ten agents with roles", beats: [5.4, 9.4] } },
        {
          // Team is clicked as the camera comes in; the tree is open just after it lands.
          slab: { ...tree, crop: { top: 0, h: 1360 }, at: pin(TREE.tree, "land1", { after: 8, max: TREE.question - 0.2 }) },
          w: 1200, tallW: 1900, tallAim: 0.24, tallPan: 0.03, lift: 90,
          caption: { text: "The chief of staff's team opens as a tree", beats: [10.2, 17.4] },
        },
        {
          // The schedule scrolls to its history of runs after the landing, and the ticket's run appears on top.
          slab: { ...hook, crop: { top: 0, h: 1130 }, at: pin(HOOK.history, "land2", { after: 10, rate: 1.7, max: HOOK.overview - 0.3 }) },
          w: 1240, tallW: 1640, tallAim: 0.16, tallPan: 0.03, lift: 50,
          caption: { text: "A support ticket starts a triage run", beats: [18.2, 25.5] },
        },
      ],
    },
    // The chief's report on a phone-width page: Listen is tapped in the wide hold, and the crash zoom lands on the player as it appears (beat 32).
    {
      kind: "punch",
      beats: [26, 40],
      enter: "whip",
      hit: 32,
      slab: { cap: "listen-web", frame: "page", at: pin(LISTEN.player, "punch", { after: 1, min: 0.5, max: LISTEN.stopped - 0.1 }) },
      region: { x: 0, y: 0.665, w: 1, h: 0.235 },
      wide: { lines: ["Monday's report", "from the chief"] },
      close: { lines: ["Listen reads", "it aloud"] },
    },
    // What needs him: a choice of pricing, the team on his phone, and a member's question.
    {
      kind: "rail",
      beats: [40, 58],
      land: [40, 46, 52],
      heroes: [
        { slab: { cap: "company-pricing-web", frame: "page" }, w: 500, tallW: 641, label: "A lead answers with options on a page" },
        { slab: { cap: "beat-company", frame: "phone" }, w: 500, tallW: 641, label: "The same team on the phone" },
        { slab: tree, w: 1120, tallW: 1040, from: TREE.question - 0.75, label: "A member's question opens from the tree" },
      ],
    },
    // The overview again: the ticket has its own agent working, and the refund waits. Then the mark.
    {
      kind: "end",
      beats: [58, 72],
      enter: "whip",
      slab: { ...hook, at: pin(HOOK.newAgent, "enter", { after: 30, min: HOOK.overview + 0.1 }) },
      w: 1150, tallW: 1000,
      mark: 64,
      caption: { text: "A refund waits for the owner's answer", beats: [58.7, 62.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
};
