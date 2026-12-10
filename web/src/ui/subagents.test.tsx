// A chat's working subagents show live above its composer, whatever its state; each opens a sheet of what it is doing.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const explore = {
  id: "sa-explore",
  description: "Find where the composer sends voice notes",
  status: "running",
  kind: "Explore",
  model: "claude-haiku-5-5",
  activity: "Reading the composer's send path",
  tools: [
    { name: "Grep", detail: "sendVoice in web/src", done: true },
    { name: "Read", detail: "web/src/ui/Composer.tsx" },
  ],
};
const waiting = { id: "sa-tests", description: "Run the e2e suite", status: "waiting", kind: "general-purpose", model: "claude-sonnet-5-5" };
const pending = { id: "sa-review", description: "Review the diff", status: "pending" };
const late = { id: "sa-late", description: "Check the docs", status: "running" };

const subagents = (topic: string, list: object[], age: Record<string, number> = {}) =>
  mock(`/subagents?topic=${topic}&subagents=${encodeURIComponent(JSON.stringify(list))}&age=${encodeURIComponent(JSON.stringify(age))}`);
const strip = () => screen.queryByRole("region", { name: "Subagents" });

test("an idle chat lists its working subagents, ticking, and each opens its sheet", async () => {
  const { user } = await openApp("#/topic/t4");
  expect(strip()).toBeNull();
  await subagents("t4", [explore, waiting], { "sa-explore": 6 * 60_000 + 12_000 });
  await waitFor(() => expect(within(strip()!).getByRole("heading")).toHaveTextContent(/^2 subagents working$/));
  const row = () => within(strip()!).getByRole("button", { name: /Find where the composer sends voice notes/ });
  expect(row().querySelector(".subagents__line")).toHaveTextContent(/^Explore · claude-haiku-5-5 · Read\(web\/src\/ui\/Composer\.tsx\)$/);
  const time = () => row().querySelector(".subagents__time")!.textContent;
  expect(time()).toMatch(/^6m 1\d+s$/);
  const first = time();
  await waitFor(() => expect(time()).not.toBe(first), { timeout: 3000 });
  expect(all(".subagents__dot.is-waiting", strip()!)).toHaveLength(1);

  await user.click(row());
  const sheet = () => screen.queryByRole("dialog", { name: "Find where the composer sends voice notes" });
  await waitFor(() => expect(sheet()).not.toBeNull());
  const facts = within(sheet()!).getAllByRole("definition");
  expect(within(sheet()!).getAllByRole("term").map((el) => el.textContent)).toEqual(["Type", "Model", "Status", "Running for", "Started", "Doing now"]);
  expect(facts[0]).toHaveTextContent(/^Explore$/);
  expect(facts[1]).toHaveTextContent(/^claude-haiku-5-5$/);
  expect(facts[2]).toHaveTextContent(/^Running$/);
  expect(facts[3].textContent).toMatch(/^6m \d+s$/);
  expect(facts[5]).toHaveTextContent(/^Reading the composer's send path$/);
  const calls = within(within(sheet()!).getByRole("list", { name: "Tool calls" })).getAllByRole("listitem");
  expect(calls.map((el) => el.textContent)).toEqual(["⏺ Grep(sendVoice in web/src)", "⏺ Read(web/src/ui/Composer.tsx)"]);
  expect(calls[0]).toHaveClass("is-done");

  // It finishes: its sheet closes, and the strip goes with the last one.
  await subagents("t4", [waiting]);
  await waitFor(() => expect(sheet()).toBeNull());
  await waitFor(() => expect(within(strip()!).getByRole("heading")).toHaveTextContent(/^1 subagent working$/));
  await subagents("t4", []);
  await waitFor(() => expect(strip()).toBeNull());
});

test("past three, the rest open from +N more", async () => {
  const { user } = await openApp("#/topic/t4");
  await subagents("t4", [explore, waiting, pending, late]);
  await waitFor(() => expect(all(".subagents__row", strip()!)).toHaveLength(3));
  await user.click(within(strip()!).getByRole("button", { name: "+1 more" }));
  const list = await screen.findByRole("dialog", { name: "4 subagents working" });
  expect(all(".subagents__task", list).map((el) => el.textContent)).toEqual([explore.description, waiting.description, pending.description, late.description]);
  await user.click(within(list).getByRole("button", { name: /Check the docs/ }));
  const sheet = within(await screen.findByRole("dialog", { name: "Check the docs" }));
  expect(sheet.getAllByRole("term").map((el) => el.textContent)).toEqual(["Status"]);
  expect(sheet.getByRole("definition")).toHaveTextContent(/^Running$/);
});
