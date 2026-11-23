// film-friends: "One project, three phones". Dessi hosts, Tom and Rui join, project trail-maps.
// Starts on the trail-maps project on Dessi's phone and ends on it, shared with Tom and Rui.
//
// Beats of plan/use-cases.md (Friends) used, in order: Dessi adds Tom and Rui as people; the
// project runs in a container and she shares it with each of them; every message says who sent
// it and the agent answers by name (the chat holds Rui's photo of the trail sign and the waypoint
// the agent adds for it); only she can end a share. Left out: the pairing codes being sent and
// Tom pairing in his browser (no capture shows a pairing), and Rui's share sheet (no capture of
// the share extension; his photo is seen where it arrived, in the chat).
import { cap, hold, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const SHARE_WEB = cap("share-project-web");
// The project in the web client at phone width: its page, then the share sheet over it.
const project: SlabDef = { cap: "share-project-web", frame: "page" };

export const friends: FilmDef = {
  slug: "film-friends",
  alt: "Friends sharing one project: the trail-maps project on Dessi's phone, Tom and Rui added as people in Settings, the project's container, the share sheet where Rui is chosen, a chat where each message is under its sender's name and the agent answers Tom and Rui by name, the question before a share ends, and the project again, now shared with both",
  poster: 42,
  shots: [
    // The project, with the title; a flight to Settings, where Tom and Rui are people.
    {
      kind: "fly",
      beats: [0, 16],
      enter: "arrive",
      title: { say: { lines: ["One project,", "three phones."], sub: ["Dessi hosts.", "Tom and Rui join."] }, beats: [0.5, 4.5] },
      land: [11],
      stations: [
        { slab: { ...project, at: hold(1) }, w: 400, tallW: 600, lift: 40, caption: { text: "Dessi hosts the trail-maps project", beats: [4.9, 8.5] } },
        {
          slab: { cap: "settings-people", frame: "browser", crop: { top: 0, h: 1150 } },
          w: 1140, tallW: 1500, tallAim: -0.16, tallPan: 0.05,
          caption: { text: "Dessi adds Tom and Rui as people", beats: [9.2, 15.7] },
        },
      ],
    },
    // What she sets up: the container, then the share. The native sheet goes menu, sheet, picker, Rui while it is lifted.
    {
      kind: "rail",
      beats: [16, 32],
      land: [16, 24],
      heroes: [
        { slab: { cap: "container-project-web", frame: "page" }, w: 520, tallW: 620, fy: 0.62, label: "The project runs in a container" },
        { slab: { cap: "share-project", frame: "phone" }, w: 560, tallW: 641, fy: 0.36, from: 3.0, rate: 1.2, label: "She shares it with each of them" },
      ],
    },
    // The shared chat on her phone; the crash zoom lands on Rui's photo, his message, and the agent's answer to him on beat 40.
    {
      kind: "punch",
      beats: [32, 48],
      hit: 40,
      slab: { cap: "beat-friends", frame: "phone" },
      region: { x: 0, y: 0.335, w: 1, h: 0.43 },
      wide: { lines: ["Every message says", "who sent it"] },
      close: { lines: ["The agent answers"], sub: ["each of them by name"] },
    },
    // The thinner bar: the question before a share ends.
    {
      kind: "fly",
      beats: [48, 54],
      enter: "whip",
      exit: "whip",
      land: [],
      stations: [{ slab: { cap: "end-share", frame: "phone" }, w: 420, tallW: 640, lift: 40, caption: { text: "Only she can end a share", beats: [48.6, 53.6] } }],
    },
    // The project again: the share with Rui is confirmed as the screen settles. Then the mark.
    {
      kind: "end",
      beats: [54, 68],
      enter: "whip",
      slab: { ...project, at: pin(SHARE_WEB.marks!.shared, "enter", { after: 26 }) },
      w: 410, tallW: 560,
      mark: 60,
      caption: { text: "trail-maps, shared with Tom and Rui", beats: [54.7, 58.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
  // Her tap on Share, as the share is confirmed.
  sfx: [{ shot: 4, cue: "enter", sound: "tap", volume: 0.6, offset: 24, what: "the share is confirmed" }],
};
