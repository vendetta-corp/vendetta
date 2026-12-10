// A voice call against mock/voice.ts, which plays the server and ElevenLabs' socket
// through the real @elevenlabs/client (transport `elevenlabs-websocket`): the owner is a
// burst of noise on a fake microphone, the voice a tone. Barge-in stops the voice and not
// the agent; progress and the reply are spoken by the provider's nudges, each sent only
// after both sides were quiet for half a second.
import { type Page, expect } from "@playwright/test";
import { MOCK, frames as framesOf, online, open, sentFrames, test } from "./helpers";

type Entry = { kind: string; at: number; [key: string]: unknown };

const log = async (): Promise<Entry[]> => (await fetch(`${MOCK}/voice-log`)).json();
const entries = async (kind: string) => (await log()).filter((e) => e.kind === kind);

/** A microphone that is silent until `speak(seconds)` plays a burst of noise on it. */
async function microphone(page: Page) {
  await page.addInitScript(() => {
    let context: AudioContext | undefined;
    let destination: MediaStreamAudioDestinationNode | undefined;
    const mic = () => {
      context ??= new AudioContext();
      destination ??= context.createMediaStreamDestination();
      return { context, destination };
    };
    navigator.mediaDevices.getUserMedia = async () => {
      const { destination } = mic();
      // A copy each time: the client stops the tracks of a stream it asked for only to check permission.
      return new MediaStream(destination.stream.getAudioTracks().map((t) => t.clone()));
    };
    (window as unknown as { speak: (seconds: number) => void }).speak = (seconds) => {
      const { context, destination } = mic();
      const buffer = context.createBuffer(1, Math.round(context.sampleRate * seconds), context.sampleRate);
      const data = buffer.getChannelData(0);
      for (let i = 0; i < data.length; i++) data[i] = (Math.random() * 2 - 1) * 0.4;
      const source = context.createBufferSource();
      source.buffer = buffer;
      source.connect(destination);
      source.start();
    };
  });
}

const speak = (page: Page, seconds: number) => page.evaluate((s) => (window as unknown as { speak: (seconds: number) => void }).speak(s), seconds);

/** Opens the app with conversations on and `script` for what the owner and agent say, and starts one with the Master. */
async function startCall(page: Page, script: Record<string, unknown> = {}) {
  await microphone(page);
  await open(page, "#/tasks");
  await fetch(`${MOCK}/voice-script`, { method: "POST", body: JSON.stringify(script) });
  const frames = sentFrames(page, ["voice_start", "voice_provider", "voice_stop", "agents"]);
  // Features arrive with the next snapshot.
  await page.reload();
  await online(page);
  await page.getByRole("button", { name: "Talk to Master" }).click();
  const panel = page.getByRole("region", { name: "Voice conversation" });
  await expect(panel).toHaveAttribute("data-phase", "listening", { timeout: 20_000 });
  return { panel, frames };
}

test("speaking over the voice stops it at once, and never the agent", async ({ page }) => {
  test.setTimeout(60_000);
  // The answer to the owner's turn comes well after the window that watches the cut response.
  const { panel, frames } = await startCall(page, { said: ["Hold on, also check the linter."], progress: [], reply: null, think_ms: 3000 });
  expect(frames.filter((f) => f.type === "voice_start")).toEqual([expect.objectContaining({ transports: ["elevenlabs-websocket"] })]);
  // The brain has ten seconds to say.
  await fetch(`${MOCK}/voice-nudge?text=${encodeURIComponent("Here is a long read of the agent's reply.")}&seconds=10`);
  await expect(panel).toHaveAttribute("data-phase", "speaking", { timeout: 10_000 });
  await expect(panel).toContainText("Here is a long read of the agent's reply.");
  // Some of it has played: the panel has spoken for a few dozen of the page's frames.
  await framesOf(page, 48);
  await speak(page, 1.5);
  await expect.poll(() => entries("interruption"), { timeout: 5000 }).toHaveLength(1);
  const cut = Date.now();
  // The interruption names the owner's new turn, and a second of the cut response follows it.
  const [interruption] = await entries("interruption");
  expect(interruption.event_id).toBeGreaterThan(interruption.cut as number);
  // The queued audio is gone, and the cut response's late pieces never play: the panel leaves
  // Speaking and stays out of it, though eight seconds were left.
  await expect(panel).not.toHaveAttribute("data-phase", "speaking", { timeout: 1500 });
  console.log(`voice stopped ${Date.now() - cut} ms after the interruption`);
  // From now until the owner's turn reaches the agent, every phase the panel takes.
  await panel.evaluate((el) => {
    const phases: string[] = [];
    (window as unknown as { phases: string[] }).phases = phases;
    new MutationObserver(() => phases.push(el.getAttribute("data-phase") ?? "")).observe(el, { attributes: true, attributeFilter: ["data-phase"] });
  });
  // The owner's turn ends and reaches the agent.
  await expect.poll(() => entries("user_transcript"), { timeout: 10_000 }).toEqual([
    expect.objectContaining({ text: "Hold on, also check the linter.", event_id: interruption.event_id }),
  ]);
  // The cut response never came back to speak in the meantime.
  expect(await page.evaluate(() => (window as unknown as { phases: string[] }).phases)).not.toContain("speaking");
  // The answer to that turn, under the interruption's own event, plays.
  await expect(panel).toHaveAttribute("data-phase", "speaking", { timeout: 5000 });
  await page.goto("/#/topic/master");
  // What the brain sent the agent, labelled Voice.
  const sent = page.locator(".message--origin", { hasText: "Hold on, also check the linter." });
  await expect(sent).toBeVisible();
  await expect(sent).toContainText("Voice");
  // Barge-in cut only the voice.
  expect(frames.filter((f) => f.type === "agents" && f.action === "interrupt")).toEqual([]);
});

test("progress and the reply are spoken while and after the agent works, each after half a second of quiet", async ({ page }) => {
  test.setTimeout(60_000);
  const { panel, frames } = await startCall(page, {
    said: ["Run the tests and tell me how it goes."],
    // Each line is due while the one before it still plays.
    ack: "On it, I'll ask it to run the whole suite now.",
    progress: ["It's running the tests now.", "Two suites left."],
    progress_ms: 600,
    reply: "All forty tests pass.",
  });
  await speak(page, 1.5);
  await expect(panel).toHaveAttribute("data-phase", "hearing", { timeout: 5000 });
  await expect.poll(async () => (await entries("spoken")).map((e) => e.text), { timeout: 30_000 }).toEqual(["On it, I'll ask it to run the whole suite now.", "It's running the tests now.", "Two suites left.", "All forty tests pass."]);
  const all = await log();
  // Each nudge went once nothing played and the owner was quiet for half a second.
  for (const sent of all.filter((e) => e.kind === "user_message")) {
    const before = all.filter((e) => e.at < sent.at);
    const lastSpoken = before.filter((e) => e.kind === "spoken").at(-1);
    const playedUntil = lastSpoken ? lastSpoken.at + (lastSpoken.seconds as number) * 1000 : 0;
    const spokeUntil = before.filter((e) => e.kind === "speech_end").at(-1)?.at ?? 0;
    expect(sent.at - Math.max(playedUntil, spokeUntil - 700)).toBeGreaterThanOrEqual(450);
    expect(sent.nonce).toMatch(/^[0-9a-f]{32}$/);
  }
  const nudged = frames.filter((f) => f.type === "voice_provider").map((f) => f.event as { kind: string; nonce: string });
  expect(nudged.map((e) => e.kind)).toEqual(["nudged", "nudged", "nudged"]);
  expect(nudged.map((e) => e.nonce)).toEqual(all.filter((e) => e.kind === "user_message").map((e) => e.nonce));
  await expect(panel).toContainText("All forty tests pass.");
  // The reply is in the chat; the brain's words and the nudges are not.
  await page.goto("/#/topic/master");
  await expect(page.locator(".message--agent", { hasText: "All forty tests pass." })).toBeVisible();
  await expect(page.locator(".message", { hasText: "Two suites left." })).toHaveCount(0);
  await expect(page.locator(".message", { hasText: "run the whole suite now" })).toHaveCount(0);
  await expect(page.getByText(/⟦vt/)).toHaveCount(0);
});

test("the rest of a cut answer follows its first piece as soon as that piece played", async ({ page }) => {
  test.setTimeout(60_000);
  const { panel } = await startCall(page, { progress: [], reply: null });
  await fetch(`${MOCK}/voice-nudge?text=${encodeURIComponent("The first piece of a long answer.")}&seconds=2`);
  await expect(panel).toHaveAttribute("data-phase", "speaking", { timeout: 10_000 });
  await fetch(`${MOCK}/voice-nudge?text=${encodeURIComponent("And the rest of it.")}&seconds=1&continue=1`);
  await expect.poll(async () => (await entries("spoken")).map((e) => e.text), { timeout: 15_000 }).toEqual(["The first piece of a long answer.", "And the rest of it."]);
  const all = await log();
  const [first] = all.filter((e) => e.kind === "spoken");
  const sent = all.filter((e) => e.kind === "user_message")[1];
  const gap = sent.at - (first.at + (first.seconds as number) * 1000);
  console.log(`continuation sent ${gap} ms after its piece played`);
  // Without the half second of quiet an ordinary nudge waits for.
  expect(gap).toBeLessThan(450);
});

test("a nudge waits while the owner speaks", async ({ page }) => {
  test.setTimeout(60_000);
  const { panel } = await startCall(page, { said: ["Let me think about the next step out loud for a while."], progress: [], reply: null });
  await speak(page, 3);
  await expect.poll(() => entries("speech"), { timeout: 5000 }).toHaveLength(1);
  await fetch(`${MOCK}/voice-nudge?text=${encodeURIComponent("It finished the build.")}`);
  await expect.poll(async () => (await entries("spoken")).map((e) => e.text), { timeout: 20_000 }).toContain("It finished the build.");
  const all = await log();
  const speechEnd = all.find((e) => e.kind === "speech_end")!;
  const sent = all.find((e) => e.kind === "user_message")!;
  // Not while the owner spoke: after their turn ended and the acknowledgement played.
  expect(sent.at).toBeGreaterThan(speechEnd.at);
  const ack = all.find((e) => e.kind === "spoken" && e.text === "On it.")!;
  expect(sent.at - (ack.at + (ack.seconds as number) * 1000)).toBeGreaterThanOrEqual(450);
  await expect(panel).toBeVisible();
});

test("a nudge waits while the turn is thinking, until the owner's turn is answered", async ({ page }) => {
  test.setTimeout(60_000);
  await startCall(page, { said: ["What did it change?"], ack: "It changed the retry helper.", progress: [], reply: null, think_ms: 2500 });
  await speak(page, 1.5);
  await expect.poll(() => entries("user_transcript"), { timeout: 10_000 }).toHaveLength(1);
  // Due while the brain still thinks about the owner's turn.
  await fetch(`${MOCK}/voice-nudge?text=${encodeURIComponent("The build finished.")}`);
  await expect.poll(async () => (await entries("spoken")).map((e) => e.text), { timeout: 20_000 }).toEqual(["It changed the retry helper.", "The build finished."]);
  const all = await log();
  const ack = all.find((e) => e.kind === "spoken" && e.text === "It changed the retry helper.")!;
  const sent = all.find((e) => e.kind === "user_message")!;
  // Not in place of the owner's turn: after its answer played, and half a second of quiet.
  expect(sent.at - (ack.at + (ack.seconds as number) * 1000)).toBeGreaterThanOrEqual(450);
});

test("the server ending it says why and closes the screen; End stops it", async ({ page }) => {
  test.setTimeout(60_000);
  const { panel, frames } = await startCall(page);
  await fetch(`${MOCK}/voice-end?reason=limit`);
  await expect(panel).toHaveCount(0);
  await expect(page.getByText("The conversation reached its time limit.")).toBeVisible();
  await expect.poll(() => entries("el_close")).toHaveLength(1);
  await page.getByRole("button", { name: "Talk to Master" }).click();
  await expect(panel).toHaveAttribute("data-phase", "listening", { timeout: 20_000 });
  await page.getByRole("button", { name: "End voice mode" }).first().click();
  await expect(panel).toHaveCount(0);
  expect(frames.filter((f) => f.type === "voice_stop")).toHaveLength(1);
});

test("a call whose first event is already live starts listening", async ({ page }) => {
  test.setTimeout(60_000);
  const { panel } = await startCall(page, { first: "live" });
  expect((await entries("phase")).map((e) => e.phase)).toEqual(["live", "live"]);
  await expect(panel).toHaveAttribute("data-phase", "listening");
});
