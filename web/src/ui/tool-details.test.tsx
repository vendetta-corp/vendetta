// Expandable tool calls and ordered Message.parts: in-place order of text, tool lines, and edit cards,
// on-demand tool_detail requests, loading state, status/input/output/truncation, absent detail,
// in-memory open-chat cache (and refresh of running calls), showToolCalls/showLiveDiffs settings, and
// no key or its marks in what the page shows.
import { expect, test } from "vitest";
import { createStore, entries, set } from "idb-keyval";
import { all, go, mock, openApp, openRuns, reloadApp, sentFrames, waitFor, within } from "../test/app";

test("renders Message.parts in order with tool lines and live-diff cards in place", async () => {
  await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1");

  const partsEl = () => document.querySelector<HTMLElement>('.live-edit[data-edit="ka1"]')?.closest<HTMLElement>(".message-parts") ?? null;
  await waitFor(() => expect(partsEl()).not.toBeNull());

  // Direct children of .message-parts follow the exact order from fixtures/kit/tool_parts.json:
  // 1. text ("Looking.")
  // 2. tool (kr1: Read(src/a.rs))
  // 3. text ("Found it, fixing.")
  // 4. the run of the calls after it (kb2 Bash, unkeyed Grep) and 5. the edit (ka1), 6. text ("Done.")
  const children = [...partsEl()!.children];
  expect(children).toHaveLength(6);
  expect(children[0]).toHaveClass("md");
  expect(children[0]).toHaveTextContent("Looking.");

  expect(children[1]).toHaveClass("tool-call");
  expect(children[1]).toHaveAttribute("data-tool-key", "kr1");
  expect(children[1]).toHaveTextContent("Read");
  expect(children[1]).toHaveTextContent("src/a.rs");

  expect(children[2]).toHaveClass("md");
  expect(children[2]).toHaveTextContent("Found it, fixing.");

  // Normal folds the calls after it into one run line; the edit's card follows it.
  expect(children[3]).toHaveClass("tool-run");
  const line = within(children[3] as HTMLElement).getByRole("button");
  expect(line).toHaveAccessibleName(/\d/);
  expect(line.querySelector(".tool-run__work")).toHaveTextContent(/^\d+$/);

  expect(children[4]).toHaveClass("live-edits");
  expect(children[4].querySelector('.live-edit[data-edit="ka1"]')).not.toBeNull();

  expect(children[5]).toHaveClass("md");
  expect(children[5]).toHaveTextContent("Done.");
});

test("expands on demand, sends tool_detail, shows loading, input, output, status, and truncation notes", async () => {
  const frames = sentFrames(["tool_detail"]);
  const { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");

  const readCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kr1"]');
  const failCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kfail1"]');
  const truncCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="ktrunc1"]');
  const missCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kmiss1"]');

  await openRuns(user, () => (readCall() && failCall() && truncCall() && missCall() ? readCall() : null));
  // Nothing fetched before the owner expands a line.
  expect(frames).toHaveLength(0);

  // Slow down the reply briefly so the loading state is visible.
  await mock("/tool-detail/delay?ms=60");
  const readBtn = within(readCall()!).getByRole("button");
  expect(readBtn).toHaveAttribute("aria-expanded", "false");

  await user.click(readBtn);
  expect(readBtn).toHaveAttribute("aria-expanded", "true");
  expect(within(readCall()!).getByRole("status")).toHaveTextContent("Loading details…");

  await waitFor(() => expect(readCall()!).toHaveAttribute("data-status", "ok"));
  expect(frames).toHaveLength(1);
  expect(frames[0]).toMatchObject({ type: "tool_detail", topic: "t1", key: "kr1" });
  expect(typeof frames[0].request).toBe("string");
  const fields = [...readCall()!.querySelectorAll(".tool-field__label")].map((label) => label.textContent);
  expect(fields).toEqual(["file_path", "limit", "offset"]);
  expect(readCall()!).toHaveTextContent("let n = 1;");
  expect(within(readCall()!).getByLabelText("Completed")).toBeInTheDocument();

  // Turn off delay for the remaining checks.
  await mock("/tool-detail/delay?ms=0");

  // Re-expanding a completed call uses the in-memory cache (no new wire request).
  await user.click(readBtn);
  expect(readBtn).toHaveAttribute("aria-expanded", "false");
  await user.click(readBtn);
  expect(readBtn).toHaveAttribute("aria-expanded", "true");
  expect(readCall()!).toHaveTextContent("let n = 1;");
  expect(frames).toHaveLength(1);

  // Failed tool call shows Failed status and error output.
  await user.click(within(failCall()!).getByRole("button"));
  await waitFor(() => expect(failCall()!).toHaveAttribute("data-status", "failed"));
  expect(failCall()!).toHaveTextContent("Failed");
  expect(failCall()!).toHaveTextContent("cargo clippy --all-targets -- -D warnings");
  expect(failCall()!).toHaveTextContent("error[E0308]: mismatched types");

  // Truncated input & output show both truncation notes.
  await user.click(within(truncCall()!).getByRole("button"));
  await waitFor(() => expect(truncCall()!).toHaveAttribute("data-status", "ok"));
  expect(truncCall()!).toHaveTextContent("Input truncated");
  expect(truncCall()!).toHaveTextContent("Output truncated");

  // Absent detail shows a quiet "Details unavailable" and keeps the tool line.
  await user.click(within(missCall()!).getByRole("button"));
  await waitFor(() => expect(missCall()!).toHaveTextContent("Details unavailable"));
  expect(missCall()!).toHaveTextContent("Read");
  expect(missCall()!).toHaveTextContent("src/gone.rs");
});

test("refreshes a running tool call when re-expanded and clears cache when leaving the chat", async () => {
  const frames = sentFrames(["tool_detail"]);
  const { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");

  const runCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="krun1"]');
  const readCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kr1"]');
  await openRuns(user, runCall);

  // First expand: running with input only, no output yet.
  await user.click(within(runCall()!).getByRole("button"));
  await waitFor(() => expect(runCall()!).toHaveAttribute("data-status", "running"));
  expect(runCall()!).toHaveTextContent("Running");
  expect(runCall()!).toHaveTextContent("cargo test --workspace --no-fail-fast");
  expect(runCall()!.querySelector('[data-section="output"]')).toBeNull();
  expect(frames.filter((f) => f.key === "krun1")).toHaveLength(1);

  // Server completes the running call.
  await mock("/tool-detail/set?key=krun1&status=ok&output=all+passed");

  // Collapse and re-expand refreshes the running call.
  await user.click(within(runCall()!).getByRole("button"));
  await user.click(within(runCall()!).getByRole("button"));
  await waitFor(() => expect(runCall()!).toHaveAttribute("data-status", "ok"));
  expect(runCall()!).toHaveTextContent("all passed");
  expect(frames.filter((f) => f.key === "krun1")).toHaveLength(2);

  // Expand kr1 once so it is cached, then leave the chat and return: cache must be cleared.
  await user.click(within(readCall()!).getByRole("button"));
  await waitFor(() => expect(readCall()!).toHaveAttribute("data-status", "ok"));
  expect(frames.filter((f) => f.key === "kr1")).toHaveLength(1);

  go("#/");
  await waitFor(() => expect(document.querySelector(".message-parts")).toBeNull());

  go("#/topic/t1");
  await openRuns(user, readCall);
  await user.click(within(readCall()!).getByRole("button"));
  await waitFor(() => expect(frames.filter((f) => f.key === "kr1")).toHaveLength(2));
});

test("shows an input as labelled fields, its prompt as Markdown", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");
  const agent = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kagent1"]');
  await openRuns(user, agent);
  // A call that describes itself shows its description, as words; one that does not, its input as code.
  const words = agent()!.querySelector(".tool-line__detail")!;
  expect(words.textContent).toBe("Fix the retry test");
  expect(words).not.toHaveClass("mono");
  const command = document.querySelector('.tool-call[data-tool-key="krun1"] .tool-line__detail')!;
  expect(command.textContent).toBe("cargo test --workspace");
  expect(command).toHaveClass("mono");
  await user.click(within(agent()!).getByRole("button"));
  await waitFor(() => expect(agent()!).toHaveAttribute("data-status", "ok"));
  const input = agent()!.querySelector<HTMLElement>('[data-section="input"]')!;
  expect([...input.querySelectorAll(".tool-field__label")].map((label) => label.textContent)).toEqual(["description", "effort", "prompt"]);
  const prompt = input.querySelector<HTMLElement>(".tool-field__prose")!;
  expect(prompt).toHaveTextContent('You are fixing a test ("retry overlap").');
  expect(within(prompt).getAllByRole("listitem")).toHaveLength(2);
  expect(input.textContent).not.toContain("\\n");
});

test("hides tool parts when showToolCalls is off while keeping text and live-diff cards", async () => {
  await openApp("#/topic/t1", { prefs: { showToolCalls: "false" } });
  await mock("/tool-parts?topic=t1");

  const partsEl = () => document.querySelector<HTMLElement>('.live-edit[data-edit="ka1"]')?.closest<HTMLElement>(".message-parts") ?? null;
  await waitFor(() => expect(partsEl()).not.toBeNull());
  expect(all(".tool-call")).toHaveLength(0);
  expect(document.querySelector('.live-edit[data-edit="ka1"]')).not.toBeNull();
  expect(partsEl()!).toHaveTextContent("Looking.");
  expect(partsEl()!).toHaveTextContent("Found it, fixing.");
  expect(partsEl()!).toHaveTextContent("Done.");
});

test("renders edit as an expandable tool line when showLiveDiffs is off", async () => {
  const frames = sentFrames(["tool_detail"]);
  const { user } = await openApp("#/topic/t1", { prefs: { showLiveDiffs: "false" } });
  await mock("/tool-parts?topic=t1");

  const editTool = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="ka1"]');
  await openRuns(user, editTool);
  expect(all(".live-edit")).toHaveLength(0);
  expect(editTool()!).toHaveTextContent("Edit");
  expect(editTool()!).toHaveTextContent("src/a.rs");

  await user.click(within(editTool()!).getByRole("button"));
  await waitFor(() => expect(editTool()!).toHaveAttribute("data-status", "ok"));
  expect(frames.at(-1)).toMatchObject({ type: "tool_detail", topic: "t1", key: "ka1" });
  expect(editTool()!).toHaveTextContent("Updated src/a.rs");
});

test("a long text part in a response with tool lines collapses and expands as plain text does", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&long=1");
  const parts = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="kr1"]')?.closest<HTMLElement>(".message-parts") ?? null;
  await waitFor(() => expect(parts()).not.toBeNull());
  // A running response shows all of it, with a way to cut it.
  const less = () => within(parts()!).queryByRole("button", { name: "Show less" });
  await waitFor(() => expect(less()).not.toBeNull());
  expect(parts()!).toHaveTextContent("Line 79 of");
  await user.click(less()!);
  // Cut: the end of the long text goes behind a button, and the tool line stays a button.
  const more = () => within(parts()!).queryByRole("button", { name: "Show more" });
  await waitFor(() => expect(more()).not.toBeNull());
  expect(parts()!).not.toHaveTextContent("Line 79 of");
  expect(parts()!.querySelector('.tool-call[data-tool-key="kr1"]')).not.toBeNull();
  await user.click(more()!);
  await waitFor(() => expect(parts()!).toHaveTextContent("Line 79 of"));
});

const MARK = "\uFDD1";

/** What the page says, to eyes and to a screen reader: its text, titles and labels. */
function said(): string {
  const labels = [...document.querySelectorAll("[title], [aria-label]")].flatMap((el) => [el.getAttribute("title"), el.getAttribute("aria-label")]);
  return [document.body.textContent, ...labels].join("\n");
}

const KEYS = /\uFDD1|kr1|kb2|krun1|kfail1|ktrunc1|kmiss1|kagent1/;

test("no key or mark shows on a tool line, folded and open, running and finished", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");
  const runCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="krun1"]');
  await waitFor(() => expect(document.querySelector(".tool-run__line")).not.toBeNull());
  expect(runCall()).toBeNull();
  expect(said()).not.toMatch(KEYS);

  await openRuns(user, runCall);
  await user.click(within(runCall()!).getByRole("button"));
  await waitFor(() => expect(runCall()!).toHaveAttribute("data-status", "running"));
  expect(said()).toContain("cargo test --workspace");
  expect(said()).not.toMatch(KEYS);

  await mock("/state?topic=t1&state=idle");
  await waitFor(() => expect([...document.querySelectorAll(".tool-run__line")].at(-1)).toHaveTextContent("Worked"));
  expect(said()).toContain("cargo test --workspace");
  expect(said()).not.toMatch(KEYS);
});

test("a chat this browser saved with marks in its text opens without them, its lines still opening", async () => {
  await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");
  const store = createStore("vendetta-state.mock", "kv");
  const line = "Bash(cargo test --workspace)";
  const saved = async () => (await entries<string, unknown>(store)).find(([, chat]) => typeof chat === "string" && chat.includes(line)) as [string, string] | undefined;
  await waitFor(async () => expect(await saved()).toBeDefined(), { timeout: 8000 });

  // As a build saved it whose kit did not know the marks; the reload is sent only what it missed.
  const [key, chat] = (await saved())!;
  await set(key, chat.replaceAll(line, `${line}${MARK}krun1${MARK}`), store);
  const { user } = await reloadApp();
  const runCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="krun1"]');
  await openRuns(user, runCall);
  expect(said()).toContain("cargo test --workspace");
  expect(said()).not.toMatch(KEYS);
  await user.click(within(runCall()!).getByRole("button"));
  await waitFor(() => expect(runCall()!).toHaveTextContent("cargo test --workspace --no-fail-fast"));
});

test("tool lines still open after the page loads again, and again", async () => {
  let { user } = await openApp("#/topic/t1");
  await mock("/tool-parts?topic=t1&extra=1");
  const store = createStore("vendetta-state.mock", "kv");
  const saved = async () => (await entries<string, unknown>(store)).some(([, chat]) => typeof chat === "string" && chat.includes("Bash(cargo test --workspace)"));
  await waitFor(async () => expect(await saved()).toBe(true), { timeout: 8000 });
  const runCall = () => document.querySelector<HTMLElement>('.tool-call[data-tool-key="krun1"]');
  for (let opening = 0; opening < 2; opening++) {
    ({ user } = await reloadApp());
    await openRuns(user, runCall);
    await user.click(within(runCall()!).getByRole("button"));
    await waitFor(() => expect(runCall()!).toHaveTextContent("cargo test --workspace --no-fail-fast"));
  }
});
