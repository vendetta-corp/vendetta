// film-video: "Edit a video with an agent, review it from your phone". Lena, project launch-film.
// Starts on the chat "40-second cut", where the agent's third cut has arrived, and ends on it,
// with her voice note sent and the agent's answer that cut 4 follows.
//
// Beats of plan/use-cases.md (Video) used: the cut arrives in the chat and opens; a frame is
// boxed with a note; In and Out on a stretch, "cut this in half"; a narration line rewritten;
// the loud moment marked on the sound's waveform; a voice note; the working line with its step.
// Order changed: the one voice-note capture of this chat is the review note ("the logo is the
// old one, the whoosh is too loud"), so it stands after the marks instead of opening the film
// as the request, and the working line follows it as the agent works on the fixes.
// Left out: the cut playing inside the chat (no capture plays it; it is seen opening in the
// viewer), and the next cut arriving with the fixes (no capture; the agent's answer that cut 4
// follows closes the film). Every capture is the web client at phone width, one world; the
// native marks capture shows another product's film, so it is not used.
import { FPS } from "../kit/grid";
import { cap, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const MARKS = cap("marks-video-web").marks!;
const VOICE = cap("voice-note-web").marks!;
const marks: SlabDef = { cap: "marks-video-web", frame: "page" };
const chat: SlabDef = { cap: "voice-note-web", frame: "page" };

export const video: FilmDef = {
  slug: "film-video",
  tone: "#b69cff",
  alt: "Reviewing an agent's video from a phone: the cut arrives in the chat and opens in the marks editor, a frame is boxed with a note, a stretch is marked to cut, a narration line is rewritten, a sound is marked on its waveform, a voice note says the rest, the working line shows the agent's step, and in the chat the agent answers that the next cut follows",
  poster: 22,
  shots: [
    // The chat with the title; the cut is tapped and opens in the viewer as the camera rests on it.
    {
      kind: "fly",
      beats: [0, 12],
      enter: "arrive",
      exit: "whip",
      title: { say: { lines: ["Edit a video", "with an agent."], sub: ["Review it", "from your phone."] }, beats: [0.5, 5] },
      land: [],
      stations: [{ slab: { ...marks, at: pin(MARKS.viewer, "land0", { after: 34, max: 3.3 }) }, w: 400, tallW: 680, lift: 40, caption: { text: "The agent's cut arrives in the chat", beats: [5.4, 11.4] } }],
    },
    // The marks editor brakes in; the crash zoom lands on the frame on beat 20, where a box is drawn around the logo and the note typed.
    {
      kind: "punch",
      beats: [12, 26],
      enter: "whip",
      hit: 20,
      // Mark is tapped and the editor opens during the wide hold; the box and its note wait for the close-up (a quarter faster than real), and stop before the seek.
      slab: { ...marks, at: (f, cue) => (f < cue.punch ? Math.min(4.7, 3.3 + f / FPS) : Math.min(MARKS.seek - 0.1, MARKS.boxed + 0.1 + ((f - cue.punch) / FPS) * 1.25)) },
      region: { x: 0, y: 0.19, w: 1, h: 0.59 },
      wide: { lines: ["Open the cut", "to mark it"] },
      close: { lines: ["Box a frame"], sub: ["Say what is wrong"] },
    },
    // Three more marks: a stretch of the film, a line of its narration, a moment of its sound.
    {
      kind: "rail",
      beats: [26, 44],
      land: [26, 32, 38],
      heroes: [
        { slab: marks, w: 480, tallW: 620, from: 10.3, rate: 1.4, label: "Mark a stretch to cut" },
        { slab: { cap: "cue-sheet-web", frame: "page" }, w: 480, tallW: 620, from: 7.4, rate: 1.3, label: "Rewrite a line of the narration" },
        { slab: { cap: "marks-audio", frame: "browser" }, w: 1120, tallW: 1040, from: 7.0, rate: 1.3, label: "Mark the loud moment on its waveform" },
      ],
    },
    // The chat again: the microphone is held and the note goes out. A flight to the agent at work lands as the full mix returns (beat 52).
    {
      kind: "fly",
      beats: [44, 58],
      enter: "whip",
      exit: "whip",
      land: [52],
      stations: [
        { slab: { ...chat, at: pin(VOICE.sent, "enter", { after: 46, max: 7.2 }) }, w: 400, tallW: 680, lift: 40, caption: { text: "Say the rest in a voice note", beats: [44.6, 49.4] } },
        { slab: { cap: "working-line-web", frame: "page", at: pin(cap("working-line-web").marks!.opened, "land1", { after: 16 }) }, w: 400, tallW: 680, lift: 40, caption: { text: "See which step it is on", beats: [52.3, 57.6] } },
      ],
    },
    // The chat it started on: the agent's answer arrives. Then the mark.
    {
      kind: "end",
      beats: [58, 72],
      enter: "whip",
      slab: { ...chat, at: pin(VOICE.answered, "enter", { after: 26 }) },
      w: 420, tallW: 640,
      mark: 64,
      caption: { text: "The next cut is on its way", beats: [58.7, 62.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
  // The phone buzzes as the agent's answer arrives.
  sfx: [{ shot: 4, cue: "enter", sound: "buzz", volume: 0.5, offset: 26, what: "the agent's answer arrives" }],
};
