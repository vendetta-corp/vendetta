// A subtitled video for the mock: its narration and on-screen text tracks,
// kept as Muxscope keeps them (normalized WebVTT) and streamed through
// `media`, and the tracks the /marks route's suggestions name.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { keptMedia as kept } from "./media";


/** A track as Muxscope keeps it: `WEBVTT`, then per cue its number, times, and escaped text. */
function normalized(cues: [number, number, string][]): string {
  const time = (ms: number) => {
    const [h, m, s] = [Math.floor(ms / 3_600_000), Math.floor(ms / 60_000) % 60, Math.floor(ms / 1000) % 60];
    const pad = (n: number, w = 2) => String(n).padStart(w, "0");
    return `${pad(h)}:${pad(m)}:${pad(s)}.${pad(ms % 1000, 3)}`;
  };
  const escape = (text: string) => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  return "WEBVTT\n\n" + cues.map(([start, end, text], i) => `${i + 1}\n${time(start)} --> ${time(end)}\n${escape(text)}\n`).join("\n");
}

const id = (bytes: Buffer) => "m-" + createHash("sha256").update(bytes).digest("hex").slice(0, 32);

function track(file_name: string, role: string, label: string, cues: [number, number, string][], language?: string, fixed?: string) {
  const bytes = Buffer.from(normalized(cues));
  const key = fixed ?? id(bytes);
  kept[key] = { mime: "text/vtt", bytes, file_name: file_name.replace(/\.srt$/, ".vtt") };
  return { id: key, file_name, role, label, ...(language ? { language } : {}), cues: cues.length };
}

/** The narration cues of fixtures/app/media-subtitles.json's intro.mp4. */
const introNarration: [number, number, string][] = [
  [0, 2500, "Most people who hate them never drove one."],
  [3000, 5400, "Scroll the comments on any post."],
  [8200, 10900, "Most people never even drove one."],
];
const introOnscreen: [number, number, string][] = [
  [0, 2500, "50% OFF"],
  [9000, 12000, "Link"],
];

/** Keeps the tracks the /marks route's video names, so their cues' words read. */
export function keepIntroTracks() {
  track("intro.narration.srt", "narration", "Narration", introNarration, undefined, "m-" + "4".repeat(32));
  track("intro.onscreen.vtt", "onscreen", "On-screen text", introOnscreen, "en", "m-" + "5".repeat(32));
}

/** A 30-second video with a narration and an on-screen text track, kept for `media`. */
export function subtitledVideo() {
  const bytes = readFileSync(new URL("../../ios/App/Tests/Media/count.mp4", import.meta.url));
  const video = id(bytes);
  kept[video] = { mime: "video/mp4", bytes, file_name: "count.mp4" };
  const subtitles = [
    track("count.narration.srt", "narration", "Narration", [
      [0, 2500, "One. Most people who hate them never drove one."],
      [3000, 5400, "Two. Scroll the comments\non any post."],
      [8200, 10900, "Three. Most people never even drove one."],
      [12000, 14000, "Four & more <3"],
    ]),
    track("count.onscreen.vtt", "onscreen", "On-screen text", [
      [0, 2500, "50% OFF"],
      [9000, 12000, "Link in bio"],
    ], "en"),
  ];
  return { id: video, mime: "video/mp4", size: bytes.length, width: 256, height: 144, duration_ms: 30000, file_name: "count.mp4", subtitles };
}
