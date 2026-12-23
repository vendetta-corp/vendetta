// film-friends: "One project, three phones". Dessi hosts, Tom and Rui join, project trail-maps.
// Starts on the trail-maps chat on Dessi's phone and ends on it.
//
// Beats of plan/use-cases.md (Friends) used, in order: Dessi adds Tom from her terminal; projects go
// both ways, so Tom's bike routes are in her inbox; every message says who sent it and the agent
// answers by name (the chat holds Rui's photo of the trail sign and the waypoint the agent adds for
// it). Left out: Tom pairing in his browser and Rui's share sheet (no captures; his photo is seen
// where it arrived, in the chat).
import { hold, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

// The shared chat in the web client at phone width.
const project: SlabDef = { cap: "friends-chat-web", frame: "page" };

export const friends: FilmDef = {
  slug: "film-friends",
  tone: "#5b9eff",
  alt: "Friends sharing one project: the trail-maps chat on Dessi's phone, Tom added with one terminal command that shows his pairing code, a project of Tom's in her inbox, and a chat where each message is under its sender's name and the agent answers Tom and Rui by name",
  poster: 34,
  shots: [
    // The project, with the title; a flight to her terminal, where Tom is added.
    {
      kind: "fly",
      beats: [0, 16],
      enter: "arrive",
      title: { say: { lines: ["One project,", "three phones."], sub: ["Dessi hosts.", "Tom and Rui join."] }, beats: [0.5, 4.5] },
      land: [11],
      stations: [
        { slab: { ...project, at: hold(1) }, w: 400, tallW: 600, lift: 40, caption: { text: "Dessi hosts the trail-maps project", beats: [4.9, 8.5] } },
        { slab: { cap: "people-add", frame: "terminal", label: "desk", crop: { top: 0, h: 1640 } }, w: 900, tallW: 1000, lift: 40, caption: { text: "One command adds Tom", beats: [9.2, 15.7] } },
      ],
    },
    // What Tom shares with her, in her inbox.
    {
      kind: "fly",
      beats: [16, 24],
      enter: "whip",
      exit: "whip",
      land: [],
      stations: [{ slab: { cap: "shared-with-you-focus", frame: "browser" }, w: 1140, tallW: 1000, lift: 40, caption: { text: "Tom's bike routes are in her inbox", beats: [16.6, 23.6] } }],
    },
    // The shared chat on her phone; the crash zoom lands on Rui's photo, his message, and the agent's answer to him on beat 32.
    {
      kind: "punch",
      beats: [24, 40],
      hit: 32,
      slab: { cap: "beat-friends", frame: "phone" },
      region: { x: 0, y: 0.335, w: 1, h: 0.43 },
      wide: { lines: ["Every message says", "who sent it"] },
      close: { lines: ["The agent answers"], sub: ["each of them by name"] },
    },
    // The chat again. Then the mark.
    {
      kind: "end",
      beats: [40, 56],
      enter: "whip",
      slab: { ...project, at: hold(1) },
      w: 410, tallW: 560,
      mark: 48,
      caption: { text: "trail-maps, on all three phones", beats: [40.7, 46.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
};
