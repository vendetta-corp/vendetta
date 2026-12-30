// The strip on a chat's message box opens its agent's background jobs, whatever its state, and each job its command and output.
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { all, mock, openAbout, openApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

const build = { id: "b1", kind: "command", title: "Build the site", command: "bun run build \\\n  --minify", output: "Collecting pages\n**not bold** https://example.com/a\n" };
const server = { id: "b2", kind: "server", title: "Start the preview server", command: "bun run dev", output: "" };
const helper = { id: "sa1", kind: "subagent", title: "Review the diff" };

const jobs = (topic: string, list: object[], more = "") => mock(`/jobs?topic=${topic}&jobs=${encodeURIComponent(JSON.stringify(list))}&age=${encodeURIComponent(JSON.stringify({ b1: 12_000, b2: 2_460_000 }))}${more}`);
/** Every read of jobs the page asked for so far. */
const asked = () => sentFrames(["agent_jobs"]).map(({ topic, job }) => ({ topic, ...(job ? { job } : {}) }));
/** Longer than the list or an open job rests between two reads: one still reading has asked again. */
const rest = () => vi.advanceTimersByTimeAsync(6000);
const listed = () => screen.queryByRole("list", { name: "Background jobs" });
const rows = () => all(".subagents__text", listed()!).map((row) => [...row.children].map((el) => el.textContent));
const sheet = (name: string) => screen.queryByRole("dialog", { name });
const section = (label: string) => document.querySelector(`.job-sheet [data-section="${label}"] code`)?.textContent;

// The page's timers also run on by themselves, as its link and the mock are real.
beforeEach(() => void vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setTimeout", "clearTimeout"] }));
afterEach(() => void vi.useRealTimers());

test("what waits on background work opens its jobs, and a job its whole command and its output, as it grows, until it ends", async () => {
  const { user } = await openApp("#/topic/t4");
  await jobs("t4", [build, server]);
  await mock(`/state?topic=t4&state=running&jobs=1&ended=${12 * 60_000}`);
  await waitFor(() => expect(strip()).toHaveTextContent(/^Background · 1 job12m$/));
  // Nothing is read before it is looked at.
  expect(asked()).toEqual([]);
  await user.click(strip()!);
  await waitFor(() => expect(rows()).toEqual([["Build the site", "Command"], ["Start the preview server", "Server"]]));
  expect(all(".subagents__time", listed()!).map((el) => el.textContent)).toEqual([expect.stringMatching(/^1\ds$/), "41m"]);

  await user.click(within(listed()!).getByRole("button", { name: /^Build the site, Command, / }));
  await waitFor(() => expect(section("command")).toBe(build.command));
  // Its own text, plain: no Markdown, no links.
  expect(section("output")).toBe(build.output);
  expect(sheet("Build the site")!.querySelector("a, strong")).toBeNull();
  await jobs("t4", [{ ...build, output: "Wrote 48 pages\n", output_truncated: true }, server]);
  await waitFor(() => expect(section("output")).toBe("Wrote 48 pages\n"));
  expect(sheet("Build the site")).toHaveTextContent("Earlier output is not shown");
  expect(asked().at(-1)).toEqual({ topic: "t4", job: "b1" });

  // No longer listed is not ended: its sheet can't tell, and goes on asking.
  await jobs("t4", [server]);
  await waitFor(() => expect(sheet("Build the site")).toHaveTextContent("Vendetta can't tell whether this job still runs."));
  expect(section("output")).toBe("Wrote 48 pages\n");

  // It ends, the last one: its sheet says so with what it printed last, and asks no more.
  await jobs("t4", [{ ...build, output: "Wrote 50 pages\n", ended: true }]);
  await mock("/state?topic=t4&state=idle");
  await waitFor(() => expect(sheet("Build the site")).toHaveTextContent("This job ended."));
  await waitFor(() => expect(strip()).toBeNull());
  expect(section("command")).toBe(build.command);
  expect(section("output")).toBe("Wrote 50 pages\n");
  const reads = asked().length;
  await rest();
  expect(asked().length).toBe(reads);
});

test("a server left running is a quiet entry on a ready chat, and beside what a running turn does", async () => {
  const { user } = await openApp("#/topic/t4");
  await jobs("t4", [server]);
  await waitFor(() => expect(strip()).toHaveTextContent(/^1 background job$/));
  expect(strip()!.querySelector(".state-dot")).toBeNull();
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(strip()!.querySelector(".strip__facts")).toHaveTextContent(/^1 job$/));
  await user.click(strip()!);
  await waitFor(() => expect(rows()).toEqual([["Start the preview server", "Server"]]));
  await user.click(within(listed()!).getByRole("button", { name: /Start the preview server/ }));
  await waitFor(() => expect(sheet("Start the preview server")).toHaveTextContent("No output yet."));
});

test("a subagent the chat lists is not a job too, and the info window lists the jobs", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock(`/subagents?topic=t1&subagents=${encodeURIComponent(JSON.stringify([{ id: "sa1", description: "Review the diff", status: "running" }]))}`);
  await jobs("t1", [build, helper]);
  await waitFor(() => expect(strip()!.querySelector(".strip__facts")).toHaveTextContent("1 subagent1 job"));
  const about = within(await openAbout(user, "Web client parity"));
  const list = await about.findByRole("list", { name: "Background jobs" });
  expect(all(".subagents__task", list).map((el) => el.textContent)).toEqual(["Build the site"]);
  await user.click(within(list).getByRole("button", { name: /Build the site/ }));
  await waitFor(() => expect(section("command")).toBe(build.command));
});

test("a harness that can't say what they are, and one too old to be asked, say so plainly", async () => {
  const { user } = await openApp("#/topic/t4");
  await jobs("t4", [build, server], "&how=untold");
  await waitFor(() => expect(strip()).toHaveTextContent(/^2 background jobs$/));
  await user.click(strip()!);
  await waitFor(() => expect(rows()).toEqual([["Command"], ["Server"]]));
  expect(within(listed()!).queryByRole("button")).toBeNull();
  expect(document.querySelector(".jobs__note")).toHaveTextContent(/^omp doesn't say what they are\.$/i);

  await openApp("#/topic/t4");
  await jobs("t4", [build], "&how=refused");
  await waitFor(() => expect(strip()).toHaveTextContent(/^1 background job$/));
  await user.click(strip()!);
  await waitFor(() => expect(document.querySelector(".jobs__note")).toHaveTextContent("Vendetta on its computer is too old to say what they are."));
  expect(listed()).toBeNull();
});

test("jobs are read only while they show on a visible page, one read at a time, and a late answer is dropped", async () => {
  const { user } = await openApp("#/topic/t4");
  await jobs("t4", [build, server], "&hold=1");
  await waitFor(() => expect(strip()).not.toBeNull());
  await user.click(strip()!);
  await waitFor(() => expect(asked()).toHaveLength(1));
  const hidden = vi.spyOn(document, "visibilityState", "get");
  const turns = (state: DocumentVisibilityState) => {
    hidden.mockReturnValue(state);
    document.dispatchEvent(new Event("visibilitychange"));
  };
  try {
    // Shown again while the first is still on its way: not asked twice.
    turns("hidden");
    turns("visible");
    await rest();
    expect(asked()).toHaveLength(1);
    turns("hidden");
    await mock("/jobs?release=1");
    await waitFor(() => expect(rows()).toHaveLength(2));
    await rest();
    expect(asked()).toHaveLength(1);
    turns("visible");
    await waitFor(() => expect(asked()).toHaveLength(2));
  } finally {
    hidden.mockRestore();
  }
  // Closed before the answer: nothing of it shows, and nothing more is asked.
  await waitFor(() => expect(rows()).toHaveLength(2));
  await mock("/jobs?hold=1");
  await user.click(within(listed()!).getByRole("button", { name: /Build the site/ }));
  await waitFor(() => expect(asked().at(-1)).toEqual({ topic: "t4", job: "b1" }));
  await user.click(within(sheet("Build the site")!).getByRole("button", { name: "Close" }));
  await user.click(strip()!);
  const reads = asked().length;
  await mock("/jobs?release=1");
  // The link brings this after the answer.
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(strip()!.querySelector(".strip__facts")).toHaveTextContent(/^2 jobs$/));
  await rest();
  expect(sheet("Build the site")).toBeNull();
  expect(asked()).toHaveLength(reads);
});
