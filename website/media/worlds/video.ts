// The video world: Lena makes product videos; her agent in launch-film cuts a film from
// screen recordings and she reviews each cut from her phone.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { type Mock, clear, connections, minute, tools, usage } from "./lib";

const asset = (name: string) => readFileSync(join(import.meta.dir, "assets", name));
const stamp = (ms: number) => {
  const pad = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${pad(Math.floor(ms / 3_600_000))}:${pad(Math.floor(ms / 60_000) % 60)}:${pad(Math.floor(ms / 1000) % 60)}.${pad(ms % 1000, 3)}`;
};

export default function video(m: Mock) {
  const w = m.world;
  const t = tools(m);
  const { said, working, ago } = t;
  clear(m);
  connections(m, "lena-films");
  usage(m, { lf1: [208_300, 1_000_000, 164], lf2: [57_900, 1_000_000, 41] }, [58, 46]);
  Object.assign(w.details, { running: "Rendering the captions pass" });
  m.custom.runningLine = () => "Burning the captions into the 9:16 cut; 4 of 6 done.";

  /** A text track as Vendetta keeps it. */
  const track = (file_name: string, role: string, label: string, cues: [number, number, string][], language?: string) => {
    const bytes = Buffer.from("WEBVTT\n\n" + cues.map(([a, b, text], i) => `${i + 1}\n${stamp(a)} --> ${stamp(b)}\n${text}\n`).join("\n"));
    const id = "m-" + createHash("sha256").update(bytes).digest("hex").slice(0, 32);
    m.media.keptMedia[id] = { mime: "text/vtt", bytes, file_name: file_name.replace(/\.srt$/, ".vtt") };
    return { id, file_name, role, label, ...(language ? { language } : {}), cues: cues.length };
  };
  const cut = m.media.keep(asset("cut-3.mp4"), "video/mp4", "cut-3.mp4", {
    width: 1280, height: 720, duration_ms: 21_000, frame_rate: 30,
    subtitles: [
      track("cut-3.narration.srt", "narration", "Narration", [
        [300, 2800, "Your agents are waiting, and you are on a train."],
        [3200, 7400, "Every one of them is on one board, sorted by what it needs from you."],
        [7800, 11600, "Answer a question on its card and the agent goes back to work."],
        [12200, 16400, "At your desk, one key lists them all."],
        [16800, 20600, "Jump to any of them without leaving the keyboard."],
      ]),
      track("cut-3.onscreen.vtt", "onscreen", "On-screen text", [
        [300, 2800, "Northwind"],
        [3200, 7400, "One board"],
        [12200, 16400, "Alt+S"],
      ], "en"),
    ],
  });
  const whoosh = m.media.keep(asset("whoosh-2.wav"), "audio/wav", "whoosh-2.wav", { duration_ms: 2600 });

  t.project("g-film", "launch-film");
  t.agent("lf1", "40-second cut", "idle", "g-film", "claude", { created_ms: ago(300) });
  t.agent("lf2", "Captions pass", "running", "g-film", "claude", { tools: [{ name: "Bash", detail: "ffmpeg -i out/cut-3-vertical.mp4 -vf subtitles=cut-3.onscreen.vtt" }] });

  said("master", 200, "owner", "Anything waiting on me?");
  said("master", 199, "agent", "**40-second cut** sent cut 3 with its narration and a new whoosh. **Captions pass** is rendering the vertical version.");

  w.add({ topic: "lf1", from: "owner", ts: ago(96), kind: "voice", text: "", format: "plain", blob: w.blob("audio/wav", w.tone(6.5, 190), { duration: 7 }), transcript: "Make me a forty second cut from yesterday's screen recordings. Start on the board, then the question, then the terminal. Keep the narration short.", outcome: "accepted" });
  said("lf1", 58, "agent", "Cut 2 is 44 seconds. The terminal section runs long, so I'd trim it next.");
  said("lf1", 41, "owner", "Trim it, and try a whoosh on the cut to the terminal.");
  said("lf1", 12, "agent", "Cut 3 is 21 seconds so far, with the narration and on-screen text as tracks you can edit, and the new whoosh on its own.\n\n[cut-3.mp4](/w/out/cut-3.mp4) · [whoosh-2.wav](/w/sfx/whoosh-2.wav)");
  w.add({ topic: "lf1", from: "agent", ts: ago(12), kind: "video", text: "", format: "plain", blob: cut });
  w.add({ topic: "lf1", from: "agent", ts: ago(12), kind: "audio", text: "whoosh on the cut to the terminal", format: "plain", blob: whoosh });

  said("lf2", 9, "owner", "Render the vertical version with the captions burned in.");
  working(
    "lf2", 1,
    "The 9:16 crop follows the pointer, so nothing important leaves the frame. Rendering each section with its captions.\n\n⏺ Bash(ffmpeg -i out/cut-3.mp4 -vf crop=608:1080)\n⏺ Bash(ffmpeg -i out/cut-3-vertical.mp4 -vf subtitles=cut-3.onscreen.vtt)",
    [["Read cut 3 and its tracks", "done"], ["Crop to 9:16 around the pointer", "done"], ["Title card", "done"], ["The board section", "done"], ["Rendering the terminal section", "active"], ["Join and check the sound", "pending"]],
  );

  m.custom.transcript = () => "The logo on the title card is the old one, and the whoosh is too loud at the end.";
  m.custom.turn = (topic: string) => {
    m.engine.setState(topic, "running");
    m.engine.setTools(topic, [{ name: "Bash", detail: "ffmpeg -i out/cut-3.mp4 -i sfx/whoosh-2.wav -filter_complex amix" }]);
    const answer = () => {
      t.live({ topic, from: "agent", text: "On it: the new logo on the title card, and the whoosh 6 dB lower with a shorter tail. Cut 4 follows when it has rendered." });
      m.engine.setState(topic, "idle");
    };
    // A clip that shows the note being sent says itself when the answer comes.
    if (process.env.WORLD_ANSWER === "beat") m.custom.beats.answer = answer;
    else m.engine.later(answer, 2600);
    return true;
  };
}
