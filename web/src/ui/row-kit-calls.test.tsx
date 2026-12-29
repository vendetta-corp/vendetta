// Chat rows ask the kit nothing as they draw: what they show is worked out once per state, and a
// row's menu and swipes only when they open (as iOS's testListedChatsAskTheKitNothingAsTheyDraw).
import { act, fireEvent, render } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { all, mock, openApp, waitFor } from "../test/app";

/** Every call into the kit's WebAssembly while `on`, by name. */
const kit = vi.hoisted(() => ({ on: false, calls: [] as string[], wrapped: new WeakSet<object>() }));

vi.mock("../kit/rust", async (importOriginal) => {
  const real = await importOriginal<Record<string, unknown>>();
  const counted = (name: string, f: (...args: unknown[]) => unknown) =>
    function (this: unknown, ...args: unknown[]) {
      if (kit.on) kit.calls.push(name);
      return f.apply(this, args);
    };
  const out: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(real)) {
    const proto = typeof value === "function" ? (value as { prototype?: object }).prototype : undefined;
    const methods = proto ? Object.getOwnPropertyNames(proto).filter((m) => m !== "constructor" && typeof Object.getOwnPropertyDescriptor(proto, m)?.value === "function") : [];
    if (proto && methods.length) {
      // A class (the chat engine): its methods are counted on its prototype, once across module resets.
      if (!kit.wrapped.has(proto)) {
        kit.wrapped.add(proto);
        for (const m of methods) Object.defineProperty(proto, m, { value: counted(`${name}.${m}`, (proto as Record<string, (...args: unknown[]) => unknown>)[m]), writable: true, configurable: true });
      }
      out[name] = value;
    } else out[name] = typeof value === "function" ? counted(name, value as (...args: unknown[]) => unknown) : value;
  }
  return out;
});

type Page = { store: { state: { topics: Record<string, { id: string; title: string }> }; changed(): void }; TopicRow: typeof import("./TopicRow").TopicRow };

function List({ round, page: { store, TopicRow } }: { round: number; page: Page }) {
  const topics = Object.values(store.state.topics) as Parameters<typeof TopicRow>[0]["topic"][];
  // A new onConfirm each round draws every row again.
  return (
    <div className="sidebar">
      {topics.map((t) => (
        <TopicRow key={t.id} topic={t} title={t.title} selected={false} onConfirm={() => void round} query="" />
      ))}
    </div>
  );
}

test("listed chats ask the kit nothing as they draw again, and build no menu until one opens", async () => {
  const { store } = await openApp("#/");
  await waitFor(() => expect(all(".sidebar .row--chat").length).toBeGreaterThan(3));
  // The page's own modules: each page load imports them afresh.
  const page: Page = { store, TopicRow: (await import("./TopicRow")).TopicRow };
  expect(Object.keys(store.state.topics).length).toBeGreaterThan(3);
  kit.calls.length = 0;
  kit.on = true;
  const view = render(<List round={0} page={page} />);
  kit.on = false;
  // Drawn the first time, no row builds its menu or its swipes.
  expect(kit.calls.filter((name) => name === "chatMenu")).toEqual([]);
  kit.calls.length = 0;
  kit.on = true;
  view.rerender(<List round={1} page={page} />);
  // A store change with the chats as they were runs every row's readers again.
  store.changed();
  kit.on = false;
  expect(kit.calls).toEqual([]);
  view.unmount();
});

test("a row swiped open builds its swipes as the swipe starts, never as the finger moves, and not again while it rests open", async () => {
  const { store } = await openApp("#/");
  await waitFor(() => expect(all(".sidebar .row--chat").length).toBeGreaterThan(3));
  const page: Page = { store, TopicRow: (await import("./TopicRow")).TopicRow };
  const view = render(<List round={0} page={page} />);
  const row = view.container.querySelector<HTMLElement>(".row--chat")!;
  const menus = () => kit.calls.filter((name) => name === "chatMenu").length;
  const at = { pointerId: 7, isPrimary: true, pointerType: "touch", clientY: 20 };
  kit.calls.length = 0;
  kit.on = true;
  act(() => void fireEvent.pointerDown(row, { ...at, clientX: 300 }));
  // Built once, as the finger lands.
  expect(menus()).toBe(1);
  kit.calls.length = 0;
  for (const x of [280, 240, 200, 160, 140]) act(() => void window.dispatchEvent(new PointerEvent("pointermove", { ...at, clientX: x })));
  expect(row).toHaveClass("is-dragging");
  expect(menus()).toBe(0);
  act(() => void window.dispatchEvent(new PointerEvent("pointerup", { ...at, clientX: 140 })));
  expect(row).toHaveClass("is-open");
  kit.calls.length = 0;
  // Resting open, it draws again with what it has.
  view.rerender(<List round={1} page={page} />);
  store.changed();
  view.rerender(<List round={2} page={page} />);
  kit.on = false;
  expect(row).toHaveClass("is-open");
  expect(menus()).toBe(0);
  view.unmount();
});

test("the list's sections are worked out once for a state of the chats, whoever shows them", async () => {
  const { store } = await openApp("#/", { prefs: { listBy: '"state"' } });
  // The list, the rail's count and Home each read them.
  await waitFor(() => expect(all(".sidebar .band").length).toBeGreaterThan(1));
  await waitFor(() => expect(all(".rail__count.is-asking")).toHaveLength(1));
  await waitFor(() => expect(all(".home__cards")).toHaveLength(1));
  const states = new Set<unknown>();
  const stop = store.subscribe(() => void states.add(store.view));
  kit.calls.length = 0;
  kit.on = true;
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(store.state.topics.t4.state).toBe("running"));
  await waitFor(() => expect(all('.band[data-band="working"] .row__title').map((el) => el.textContent)).toContain("Checkout copy"));
  kit.on = false;
  stop();
  // By state, and by project for the tree.
  const runs = kit.calls.filter((name) => name === "listSections").length;
  expect(runs).toBeGreaterThan(0);
  expect(runs).toBeLessThanOrEqual(2 * states.size);
});

test("a snoozed chat's row is its title alone, and says the rest again once its snooze ends", async () => {
  const { store } = await openApp("#/");
  await waitFor(() => expect(all(".sidebar .row--chat").length).toBeGreaterThan(3));
  const { TopicRow } = await import("./TopicRow");
  const topic = { ...store.state.topics.t4, snoozedUntilMs: Date.now() + 1500 };
  const view = render(<TopicRow topic={topic} title={topic.title} selected={false} onConfirm={() => undefined} query="" />);
  const row = view.container.querySelector<HTMLElement>(".row--chat")!;
  expect(row).toHaveClass("is-over");
  expect(row.querySelector(".row__bottom")).toBeNull();
  await waitFor(() => expect(row).not.toHaveClass("is-over"), { timeout: 4000 });
  expect(row.querySelector(".row__bottom")).not.toBeNull();
  view.unmount();
});

test("notices are read from the kit once per root-chat change, not on replies in other chats", async () => {
  const { store } = await openApp("#/");
  await mock("/alert?topic=&text=Disk+almost+full");
  await waitFor(() => expect(store.state.messages[""]?.some((m) => m.text === "Disk almost full")).toBe(true));
  kit.calls.length = 0;
  kit.on = true;
  // Another chat changes state: the root chat and its read mark did not move.
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(store.state.topics.t4.state).toBe("running"));
  store.changed();
  const afterOther = kit.calls.filter((name) => name === "ChatEngine.notices").length;
  // Marking root notices read moves `rootRead`: asked once.
  kit.calls.length = 0;
  store.markRead(undefined);
  const afterRead = kit.calls.filter((name) => name === "ChatEngine.notices").length;
  kit.on = false;
  expect(afterOther).toBe(0);
  expect(afterRead).toBe(1);
});
