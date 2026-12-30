// What a word from an agent draws again: its own row, and nothing of the list.
import { act } from "@testing-library/react";
import type { FunctionComponent } from "react";
import { expect, test, vi } from "vitest";
import { all, mock, openApp, type Opened, waitFor } from "../test/app";

const seen = vi.hoisted(() => ({ rows: [] as string[], kit: [] as string[] }));

vi.mock("./MessageRow", async (importOriginal) => {
  const real = await importOriginal<typeof import("./MessageRow")>();
  const { memo } = await import("react");
  const draw = (real.MessageRow as unknown as { type: FunctionComponent<{ message: { id: string } }> }).type;
  return {
    ...real,
    MessageRow: memo(function Counted(props: { message: { id: string } }) {
      seen.rows.push(props.message.id);
      return draw(props);
    }),
  };
});

vi.mock("../kit/rust", async (importOriginal) => {
  const real = await importOriginal<Record<string, (...args: unknown[]) => unknown>>();
  const counted = Object.fromEntries(
    ["listView", "listSections", "projectSummaries", "listSiblings"].map((name) => [name, (...args: unknown[]) => (seen.kit.push(name), real[name](...args))]),
  );
  return { ...real, ...counted };
});

/** The history and the project files the app reads as it starts are in: each rightly works out the projects' counts again. */
const started = (store: Opened["store"]) =>
  waitFor(() => {
    expect(store.history).toBeDefined();
    expect(store.projectFiles).toBeDefined();
  });

test("a message in the open chat draws its own row, and those before the last not again", async () => {
  const { store } = await openApp("#/topic/t4");
  await mock("/say?topic=t4&text=First");
  await waitFor(() => expect(store.state.messages.t4.at(-1)?.text).toBe("First"));
  await waitFor(() => expect(all(".chat__scroll [data-message]").at(-1)).toHaveTextContent("First"));
  const before = all(".chat__scroll [data-message]").map((row) => row.dataset.message!);
  expect(before.length).toBeGreaterThan(3);
  seen.rows.length = 0;
  await mock("/say?topic=t4&text=Second");
  await waitFor(() => expect(all(".chat__scroll [data-message]").at(-1)).toHaveTextContent("Second"));
  expect(seen.rows).toContain(all(".chat__scroll [data-message]").at(-1)!.dataset.message);
  // The one before it may draw again: the new one follows it.
  expect(seen.rows.filter((id) => before.slice(0, -1).includes(id))).toEqual([]);
});

for (const listBy of ["state", "project"])
  test(`one more message in an unread chat works out nothing of the list by ${listBy}`, async () => {
    const { store } = await openApp("#/", { prefs: { listBy: JSON.stringify(listBy) } });
    const say = async (text: string) => {
      await mock(`/say?topic=t4&text=${text}`);
      await waitFor(() => expect(store.state.messages.t4.at(-1)?.text).toBe(text));
      await waitFor(() => expect(all(".sidebar .row--chat").some((row) => row.textContent?.includes(text))).toBe(true));
    };
    await say("First");
    await started(store);
    seen.kit.length = 0;
    await say("Second");
    expect(seen.kit).toEqual([]);
  });

test("live text in an open logged chat works out nothing of the list and draws only the writing row", async () => {
  const { store } = await openApp("#/topic/t1", { before: () => mock("/log/live?topic=t1&chat=c-parity&clear=1") });
  await waitFor(() => expect(all(".chat__scroll [data-message]").length).toBe(3));
  const push = (frame: object) => mock(`/log/text?frame=${encodeURIComponent(JSON.stringify(frame))}`);
  await push({ type: "reply_text", topic: "t1", reset: true, blocks: [{ block: "r.1", at: 0, text: "Start" }] });
  await waitFor(() => expect(all(".chat__scroll [data-message]").at(-1)).toHaveTextContent("Start"));
  await started(store);
  // Drawn within `act`, so that nothing else of the app's start falls in between.
  act(() => {});
  seen.rows.length = 0;
  seen.kit.length = 0;
  // Nothing else of the app hears of it: every other view draws on `changed`.
  const others = vi.fn();
  const stop = store.subscribe(others);
  act(() => store.handle({ type: "reply_text", topic: "t1", blocks: [{ block: "r.1", at: 5, text: " growing" }] }));
  stop();
  await waitFor(() => expect(all(".chat__scroll [data-message]").at(-1)).toHaveTextContent("Start growing"));
  expect(seen.rows).toEqual(["written~r.1"]);
  expect(seen.kit).toEqual([]);
  expect(others).not.toHaveBeenCalled();
});

/** The longest queue of state updates a component on the page holds. React queues an update to the value already held, and frees it only as the component next draws. */
function longestQueue(container: HTMLElement): number {
  type Update = { next: Update };
  type Hook = { queue?: { pending?: Update | null } | null; next?: Hook | null };
  type Fiber = { tag: number; memoizedState: Hook | null; child: Fiber | null; sibling: Fiber | null; stateNode: { current: Fiber } };
  const FUNCTION = [0, 11, 15];
  const key = Object.keys(container).find((name) => name.startsWith("__reactContainer$"))!;
  let hooks = 0;
  let longest = 0;
  const walk = (first: Fiber | null) => {
    for (let fiber = first; fiber; fiber = fiber.sibling) {
      for (let hook = FUNCTION.includes(fiber.tag) ? fiber.memoizedState : null; hook; hook = hook.next ?? null) {
        hooks++;
        const last = hook.queue?.pending;
        let length = last ? 1 : 0;
        for (let update = last?.next; update && update !== last; update = update.next) length++;
        longest = Math.max(longest, length);
      }
      walk(fiber.child);
    }
  };
  walk((container as unknown as Record<string, Fiber>)[key].stateNode.current);
  // Fewer: React keeps them elsewhere now, and this sees nothing.
  expect(hooks).toBeGreaterThan(100);
  return longest;
}

test("events that change nothing on the page leave nothing behind in it", async () => {
  const { store, container } = await openApp("#/topic/t4");
  await waitFor(() => expect(all("img").length).toBeGreaterThan(0));
  // The app's start leaves a few of its own.
  const before = longestQueue(container);
  for (let i = 0; i < 50; i++) act(() => store.changed());
  expect(longestQueue(container)).toBeLessThan(before + 10);
});
