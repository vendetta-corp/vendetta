// Command mode, phase 3: what needs the owner pinned atop the Master as cards,
// approvals by voice with a read-back and a window to cancel, the words that
// always work, the tick while the Master thinks, and barge-in.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { MOCK, agentsSent, commandMode, open, sentFrames, test, watchAlerts } from "./helpers";

/**
 * The owner, as the page hears them: `say(text)` plays a short stretch of
 * speech as the microphone, and the device's speech recognition (a stand-in
 * for the browser's on-device one) hears `text` in it.
 */
async function owner(page: Page, timers: Record<string, number> = {}, onDevice = true) {
  const audio = readFileSync(new URL("../src/test/audio/speech-in-noise.wav", import.meta.url));
  await page.route("**/__mic.wav", (route) => route.fulfill({ body: audio, contentType: "audio/wav" }));
  await page.addInitScript(({ timers, onDevice }) => {
    (window as unknown as { VENDETTA_TEST: Record<string, number> }).VENDETTA_TEST = timers;
    type Listener = { onresult: ((e: unknown) => void) | null; onend: (() => void) | null; results: { transcript: string; final: boolean }[] };
    const live: Listener[] = [];
    class Recognition {
      continuous = false;
      interimResults = false;
      lang = "en-US";
      processLocally = false;
      onresult: ((e: unknown) => void) | null = null;
      onend: (() => void) | null = null;
      onerror: (() => void) | null = null;
      results: { transcript: string; final: boolean }[] = [];
      static async available(options: { processLocally: boolean }) {
        return options.processLocally ? "available" : "unavailable";
      }
      start() {
        live.push(this);
      }
      stop() {
        this.abort();
      }
      abort() {
        const at = live.indexOf(this);
        if (at >= 0) live.splice(at, 1);
      }
    }
    const emit = (r: Listener, index: number) =>
      r.onresult?.({ resultIndex: index, results: Object.assign(r.results.map((x) => Object.assign([{ transcript: x.transcript }], { isFinal: x.final })), { length: r.results.length }) });
    // Without on-device recognition the browser has none at all: the server transcribes.
    (window as unknown as { SpeechRecognition: unknown }).SpeechRecognition = onDevice ? Recognition : undefined;
    (window as unknown as { webkitSpeechRecognition: unknown }).webkitSpeechRecognition = undefined;
    let destination: MediaStreamAudioDestinationNode | undefined;
    let buffer: AudioBuffer | undefined;
    navigator.mediaDevices.getUserMedia = async () => {
      const context = new AudioContext();
      buffer = await context.decodeAudioData(await (await fetch("/__mic.wav")).arrayBuffer());
      destination = context.createMediaStreamDestination();
      return destination.stream;
    };
    const w = window as unknown as { say: (text: string) => Promise<void>; heard: string[]; hearing: () => boolean };
    w.heard = [];
    // The line shows Listening before its recognizer starts; words said before that reach no one.
    w.hearing = () => !!destination && !!buffer && (!onDevice || live.length > 0);
    w.say = async (text: string) => {
      if (!w.hearing()) throw new Error("nothing is listening yet");
      w.heard.push(text);
      // Both are there once it hears.
      const context = destination!.context;
      const source = context.createBufferSource();
      source.buffer = buffer!;
      source.connect(destination!);
      // About two seconds of the recording's speech: a short utterance.
      source.start(0, 1.8, 2);
      for (const r of live) {
        r.results.push({ transcript: text, final: false });
        emit(r, r.results.length - 1);
      }
      // sleep-ok: the stand-in recognizer hears the two seconds of speech the audio source plays.
      await new Promise((resolve) => setTimeout(resolve, 2000));
      for (const r of live) {
        const last = r.results.at(-1);
        if (last) last.final = true;
        emit(r, r.results.length - 1);
      }
    };
  }, { timers, onDevice });
}

async function say(page: Page, text: string) {
  await expect.poll(() => page.evaluate(() => (window as unknown as { hearing: () => boolean }).hearing()), { timeout: 20_000 }).toBe(true);
  await page.evaluate((t) => (window as unknown as { say: (t: string) => Promise<void> }).say(t), text);
}
const line = (page: Page) => page.getByRole("region", { name: "Command line" });
const status = (page: Page) => line(page).getByRole("status");
const card = (page: Page, title: string) => page.getByTestId("priority-card").filter({ hasText: title });

async function enter(page: Page) {
  await commandMode(page);
  await expect(status(page)).toHaveText("Listening", { timeout: 20_000 });
}

/** The line has settled into listening for the owner, after whatever it was reading. */
async function listening(page: Page) {
  await expect(status(page)).toHaveText("Listening", { timeout: 20_000 });
  // Not still hearing the owner's last words.
  await expect(line(page).getByTestId("line-detail")).toHaveText(/^(Say what you need\.|looking at )/, { timeout: 20_000 });
}

test("what waits shows pinned atop the Master; a new approval comes after a tone, spoken at once, and its buttons answer it", async ({ page }) => {
  await owner(page);
  const alerts = await watchAlerts(page);
  const narrated = sentFrames(page, ["narrate"]);
  const presses = sentFrames(page, ["press"]);
  const commands = sentFrames(page, ["command"]);
  await open(page, "#/");
  await enter(page);
  // Already waiting when the line opened: shown, not spoken.
  await expect(card(page, "Release notes")).toContainText("git push origin main");
  await expect(card(page, "Fix the HUD resize")).toContainText("Where should the HUD anchor?");
  // A member's question stays with its manager; its approvals would show.
  await expect(card(page, "Resumed audit")).toHaveCount(0);
  expect(narrated).toEqual([]);
  await alerts.clear();
  await fetch(`${MOCK}/command-approval?topic=t4`);
  const deploy = card(page, "Checkout copy");
  await expect(deploy).toContainText("./deploy.sh --env staging");
  await expect(page.getByRole("region", { name: "Needs you" }).getByRole("heading")).toHaveText("Needs you 3");
  await expect(status(page)).toHaveText("Speaking", { timeout: 10_000 });
  await expect.poll(() => narrated.map((f) => f.text)).toEqual(["Checkout copy wants to run ./deploy.sh --env staging. Say allow or deny."]);
  expect((await alerts.seen()).tones).toEqual(expect.arrayContaining([660, 990]));
  // Its chat link opens the agent beside the Master.
  await deploy.getByRole("button", { name: /Open/ }).click();
  await expect(page.getByRole("complementary", { name: "Agent" }).locator(".chat__head h1")).toHaveText("Checkout copy");
  // The Master is told by the chat's own conversation hash, though no reply has linked it.
  const hash = createHash("sha256").update("k-t4").digest("hex").slice(0, 32);
  expect(commands.at(-1)).toEqual({ type: "command", on: true, looking_at: hash });
  await page.screenshot({ path: test.info().outputPath("cards.png") });
  await deploy.getByRole("button", { name: /Allow once/ }).click();
  await expect.poll(() => presses.map((p) => String(p.data))).toEqual([expect.stringMatching(/^a:t4dialog\d+:allow$/)]);
  await expect(deploy).toHaveCount(0);
});

test("one agent's several approvals offer no word and no key, which could not tell them apart", async ({ page }) => {
  await owner(page);
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/");
  await enter(page);
  await fetch(`${MOCK}/command-approval?topic=t4&call=review`);
  const copies = card(page, "Checkout copy");
  await expect(copies.locator(".priority-card__hint")).toHaveText("or say allow or deny with its name");
  await fetch(`${MOCK}/command-approval?topic=t4&call=links`);
  await expect(copies).toHaveCount(2);
  await expect(copies.locator(".priority-card__hint")).toHaveText(["", ""]);
  await copies.first().getByRole("button", { name: /Open/ }).click();
  await expect(copies.first().getByRole("button", { name: /Close/ })).toBeVisible();
  await expect(copies.locator("kbd")).toHaveCount(0);
  expect(presses).toEqual([]);
});

test("Back to call sets the waiting cards aside until a new one comes, as on iOS", async ({ page }) => {
  await owner(page);
  await open(page, "#/");
  await enter(page);
  await expect(card(page, "Release notes")).toBeVisible();
  if (process.env.COMMAND_SHOTS) await page.locator(".priority").screenshot({ path: `${process.env.COMMAND_SHOTS}/command-cards.png` });
  await page.getByRole("button", { name: "Back to call" }).click();
  await expect(page.getByTestId("priority-card")).toHaveCount(0);
  if (process.env.COMMAND_SHOTS) await page.screenshot({ path: `${process.env.COMMAND_SHOTS}/command-aside.png` });
  // A new one brings them all back.
  await fetch(`${MOCK}/command-approval?topic=t4`);
  await expect(card(page, "Checkout copy")).toContainText("./deploy.sh --env staging");
  await expect(card(page, "Release notes")).toBeVisible();
  await expect(page.getByRole("region", { name: "Needs you" }).getByRole("heading")).toHaveText("Needs you 3");
});

test("allow by voice is read back, counts down, and goes from this device as the button does", async ({ page }) => {
  test.setTimeout(60_000);
  await owner(page, { APPROVAL_CANCEL_MS: 4000 });
  const narrated = sentFrames(page, ["narrate"]);
  const presses = sentFrames(page, ["press"]);
  const voice = sentFrames(page, ["send"]);
  await open(page, "#/");
  await enter(page);
  await say(page, "Allow.");
  await expect.poll(() => narrated.map((f) => f.text), { timeout: 15_000 }).toEqual(["Allowing Bash: git push origin main for Release notes. Say cancel to stop."]);
  const release = card(page, "Release notes");
  await expect(release.getByRole("status")).toContainText("Allowing…");
  // After the read-back, the window counts down.
  await expect(release.getByRole("status")).toContainText(/Allowing in \d s/, { timeout: 15_000 });
  await page.screenshot({ path: test.info().outputPath("read-back.png") });
  await expect.poll(() => presses.map((p) => p.data), { timeout: 10_000 }).toEqual(["a:t3dialog:allow"]);
  await expect(release).toHaveCount(0);
  // The word never reached the Master.
  expect(voice.filter((f) => f.topic === "master")).toEqual([]);
});

test("cancel within the window, said or pressed, answers nothing", async ({ page }) => {
  test.setTimeout(90_000);
  await owner(page, { APPROVAL_CANCEL_MS: 60_000 });
  const narrated = sentFrames(page, ["narrate"]);
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/");
  await enter(page);
  await say(page, "Deny");
  const release = card(page, "Release notes");
  await expect(release.getByRole("status")).toContainText("Denying", { timeout: 15_000 });
  await expect(release.getByRole("status")).toContainText(/Denying in \d+ s/, { timeout: 15_000 });
  await say(page, "Cancel.");
  await expect(release.getByRole("status")).toHaveCount(0, { timeout: 15_000 });
  await expect.poll(() => narrated.map((f) => f.text), { timeout: 15_000 }).toContain("Cancelled. Release notes still waits.");
  await listening(page);
  await say(page, "allow");
  await expect(release.getByRole("status")).toContainText("Allowing", { timeout: 15_000 });
  await release.getByRole("button", { name: "Cancel" }).click();
  await expect(release.getByRole("status")).toHaveCount(0);
  await expect(release.getByRole("button", { name: /Allow once/ })).toBeVisible();
  expect(presses).toEqual([]);
});

test("with several approvals and none in view, allow says which wait and answers none; naming one picks it", async ({ page }) => {
  test.setTimeout(60_000);
  await owner(page, { APPROVAL_CANCEL_MS: 60_000 });
  const narrated = sentFrames(page, ["narrate"]);
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/");
  await enter(page);
  await fetch(`${MOCK}/command-approval?topic=t4`);
  await expect(card(page, "Checkout copy")).toBeVisible();
  await expect.poll(() => narrated.length, { timeout: 15_000 }).toBe(1);
  await listening(page);
  await say(page, "allow");
  await expect.poll(() => narrated.map((f) => f.text).at(-1), { timeout: 15_000 }).toBe("2 approvals wait: Checkout copy and Release notes. Say allow or deny with the agent's name, or open its chat.");
  await expect(page.locator(".priority-card__pending")).toHaveCount(0);
  await listening(page);
  await say(page, "allow release notes");
  await expect(card(page, "Release notes").getByRole("status")).toContainText("Allowing", { timeout: 15_000 });
  await expect(card(page, "Checkout copy").getByRole("status")).toHaveCount(0);
  expect(presses).toEqual([]);
});

test("the words: mute and unmute, repeat, stop, and end, none sent to the Master", async ({ page }) => {
  test.setTimeout(90_000);
  await owner(page);
  const narrated = sentFrames(page, ["narrate"]);
  const sends = sentFrames(page, ["send"]);
  await open(page, "#/");
  await enter(page);
  await say(page, "Mute");
  await expect(status(page)).toHaveText("Muted", { timeout: 15_000 });
  // Muted, nothing is recorded or sent, but "unmute" on its own still lifts it.
  await say(page, "unmute");
  await listening(page);
  await fetch(`${MOCK}/command-feed`);
  await expect.poll(() => narrated.length, { timeout: 15_000 }).toBe(1);
  await listening(page);
  await say(page, "Repeat that.");
  // Read again, from the narration kept the first time.
  await expect(status(page)).toHaveText("Speaking", { timeout: 15_000 });
  // Stop, said over the reading: it stops.
  await say(page, "Stop");
  await listening(page);
  await say(page, "End.");
  // Back where the owner was when the line began.
  await expect(page).toHaveURL(/#\/$/, { timeout: 15_000 });
  expect(sends.filter((f) => f.topic === "master")).toEqual([]);
});

test("while the Master thinks a quiet tick plays; the first word read stops it, and stop said ends the turn", async ({ page }) => {
  test.setTimeout(90_000);
  await owner(page, { COMMAND_TICK_MS: 300 });
  const alerts = await watchAlerts(page);
  const interrupts = agentsSent(page, "interrupt");
  await open(page, "#/", {}, { commandTurn: 3000 });
  await enter(page);
  const ticks = async () => (await alerts.seen()).tones.filter((t) => t === 1320).length;
  // Anything else goes to the Master, as a voice prompt.
  await say(page, "What's new?");
  await expect(status(page)).toHaveText("Thinking", { timeout: 15_000 });
  await expect.poll(ticks, { timeout: 10_000 }).toBeGreaterThan(1);
  await page.screenshot({ path: test.info().outputPath("thinking.png") });
  await expect(status(page)).toHaveText("Speaking", { timeout: 15_000 });
  const spoken = await ticks();
  // sleep-ok: a tick's length, in which no tick may sound while it speaks.
  await page.waitForTimeout(Number(process.env.VENDETTA_TEST_COMMAND_TICK_MS) || 900);
  expect(await ticks()).toBe(spoken);
  await listening(page);
  // A long turn this time: "stop" while it thinks ends it, and the tick with it.
  await fetch(`${MOCK}/delay?request=commandTurn&ms=30000`);
  await say(page, "Tell me about the deploy");
  await expect(status(page)).toHaveText("Thinking", { timeout: 15_000 });
  await expect(line(page).getByRole("button", { name: "Stop" })).toBeEnabled({ timeout: 10_000 });
  await say(page, "stop");
  await expect.poll(() => interrupts.map((a) => a.topic), { timeout: 15_000 }).toEqual(["master"]);
  const stopped = await ticks();
  await listening(page);
  expect(await ticks()).toBeLessThanOrEqual(stopped + 1);
});

test("barge-in: on by default here, talking over the Master stops it; the reader's own voice never does; the setting off keeps reading", async ({ page }) => {
  test.setTimeout(90_000);
  await owner(page);
  const narrated = sentFrames(page, ["narrate"]);
  await open(page, "#/");
  await enter(page);
  // Read through with nobody speaking: the reading's own sound never interrupts it.
  await fetch(`${MOCK}/command-feed`);
  await expect(status(page)).toHaveText("Speaking", { timeout: 15_000 });
  await listening(page);
  expect(narrated.length).toBe(1);
  await fetch(`${MOCK}/command-feed`);
  await expect(status(page)).toHaveText("Speaking", { timeout: 15_000 });
  await say(page, "Hold on, tell me about the push first");
  await expect(status(page)).not.toHaveText("Speaking", { timeout: 15_000 });
});

test("barge-in set off stays off in command mode", async ({ page }) => {
  test.setTimeout(60_000);
  await owner(page);
  await open(page, "#/", { voiceBargeIn: "false" });
  await enter(page);
  await fetch(`${MOCK}/command-feed`);
  await expect(status(page)).toHaveText("Speaking", { timeout: 15_000 });
  const read = Date.now();
  await say(page, "Hold on");
  // Still reading after the owner spoke: it reads to its end (six seconds of narration).
  if (Date.now() - read < 5000) await expect(status(page)).toHaveText("Speaking");
  await listening(page);
});

test("without on-device recognition a short utterance is transcribed by Vendetta first: a word is handled here, anything else goes to the Master as its text", async ({ page }) => {
  test.setTimeout(90_000);
  await owner(page, { APPROVAL_CANCEL_MS: 4000 }, false);
  const narrated = sentFrames(page, ["narrate"]);
  const presses = sentFrames(page, ["press"]);
  const sends = sentFrames(page, ["send"]);
  const transcribes = sentFrames(page, ["transcribe"]);
  await open(page, "#/");
  await fetch(`${MOCK}/transcripts?text=${encodeURIComponent("Allow.")}&text=${encodeURIComponent("What's new?")}`);
  await enter(page);
  await say(page, "Allow.");
  await expect.poll(() => narrated.map((f) => f.text), { timeout: 15_000 }).toEqual(["Allowing Bash: git push origin main for Release notes. Say cancel to stop."]);
  await expect.poll(() => presses.map((p) => p.data), { timeout: 20_000 }).toEqual(["a:t3dialog:allow"]);
  await listening(page);
  await say(page, "What's new?");
  // Sent once, as the text Vendetta already made of it, not as the recording again.
  await expect.poll(() => sends.filter((f) => f.topic === "master").map((f) => ({ text: f.text, attachments: f.attachments })), { timeout: 15_000 }).toEqual([{ text: "What's new?", attachments: undefined }]);
  await expect(status(page)).toHaveText("Thinking", { timeout: 15_000 });
  const asked = (await (await fetch(`${MOCK}/transcribe-log`)).json()) as { mime: string; size: number }[];
  expect(asked.length).toBe(2);
  expect(asked[0].size).toBeGreaterThan(0);
  // As the protocol has it: the request and the voice's type and base64 bytes, nothing else.
  expect(Object.keys(transcribes[0]).sort()).toEqual(["request", "type", "voice"]);
  expect(Object.keys(transcribes[0].voice as object).sort()).toEqual(["data", "mime"]);
});
