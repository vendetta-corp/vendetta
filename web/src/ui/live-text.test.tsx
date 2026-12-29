// A reply shown while its agent writes it (`live_text`, `reply_text`: docs/app-protocol.md, "A reply as it is written").
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { FunctionComponent } from "react";
import { act, fireEvent } from "@testing-library/react";
import { expect, onTestFinished, test, vi } from "vitest";
import { all, mock, openApp, screen, sentFrames, waitFor, within } from "../test/app";

const seen = vi.hoisted(() => ({ rows: [] as string[] }));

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

interface FixtureStep {
  what: string;
  frame?: Record<string, unknown>;
  rows?: { key: number; kind: string; source?: string; message?: { text: string; from?: string } }[];
  unlinked?: boolean;
  draws: { id: string; text: string; writing?: boolean }[];
}

const fixture = JSON.parse(readFileSync(resolve(import.meta.dirname, "../../../fixtures/kit/written.json"), "utf8")) as {
  steps: FixtureStep[];
};

const CHAT = "c-parity";
const live = (chat = CHAT) => mock(`/log/live?topic=t1&chat=${chat}`);
const pushText = (frame: Record<string, unknown>) => mock(`/log/text?frame=${encodeURIComponent(JSON.stringify(frame))}`);
const pushRow = (fields: object, chat = CHAT) => mock(`/log/row?chat=${chat}&row=${encodeURIComponent(JSON.stringify(fields))}`);
const main = () => screen.getByRole("main", { name: "Web client parity" });
const rows = () => all(".chat__scroll [data-message]");
const asked = () => sentFrames(["live_text"]);

test("asks for live text while a logged chat shows and this tab is visible, and again on reconnect", async () => {
  const { store } = await openApp("#/topic/t1", { before: () => live() });
  await waitFor(() => expect(asked().at(-1)).toEqual({ type: "live_text", topic: "t1" }));
  const hidden = vi.spyOn(document, "visibilityState", "get");
  onTestFinished(() => hidden.mockRestore());

  // Tab hidden: asks for nothing.
  hidden.mockReturnValue("hidden");
  await act(async () => void document.dispatchEvent(new Event("visibilitychange")));
  await waitFor(() => expect(asked().at(-1)).toEqual({ type: "live_text" }));

  // Tab visible again: asks again.
  hidden.mockReturnValue("visible");
  await act(async () => void document.dispatchEvent(new Event("visibilitychange")));
  await waitFor(() => expect(asked().at(-1)).toEqual({ type: "live_text", topic: "t1" }));

  // Leaving the chat stops asking.
  await act(async () => void store.show({ kind: "home" }));
  await waitFor(() => expect(asked().at(-1)).toEqual({ type: "live_text" }));

  // Reopening a logged chat asks again; a chat without log does not.
  await act(async () => void store.show({ kind: "topic", topic: "t4" }));
  expect(asked().at(-1)).toEqual({ type: "live_text" });
  await act(async () => void store.show({ kind: "topic", topic: "t1" }));
  await waitFor(() => expect(asked().at(-1)).toEqual({ type: "live_text", topic: "t1" }));

  // Reconnect asks again on the new connection.
  const countBefore = asked().length;
  await mock("/link?drop");
  await waitFor(() => expect(asked().length).toBeGreaterThan(countBefore));
  expect(asked().at(-1)).toEqual({ type: "live_text", topic: "t1" });
});

test("replays the written fixture: grows, becomes its row, taken back, inert while writing, and redraws no earlier rows", async () => {
  const { store } = await openApp("#/topic/t1", { before: () => live() });
  await waitFor(() => expect(rows().length).toBe(3));
  const initialIds = rows().map((el) => el.dataset.message!);
  let rowCount = 1;

  for (const step of fixture.steps.slice(1)) {
    if (step.frame) {
      seen.rows.length = 0;
      await pushText(step.frame);
    } else if (step.rows) {
      for (const r of step.rows.slice(rowCount)) {
        await pushRow({ kind: r.kind, text: r.message?.text ?? "", source: r.source });
      }
      rowCount = step.rows.length;
    } else if (step.unlinked) {
      await mock("/link?refuse&drop");
      await waitFor(() => expect(store.isOnline).toBe(false));
      onTestFinished(() => mock("/link?clear").then(() => {}));
    }

    const expected = step.draws.slice(1);
    await waitFor(() => {
      const added = rows().slice(initialIds.length);
      expect(added.map((el) => el.dataset.message)).toEqual(expected.map((d) => d.id));
    });

    for (const d of expected) {
      await waitFor(() => {
        const el = main().querySelector(`[data-message="${d.id}"]`) as HTMLElement;
        expect(el).toBeTruthy();
        // Short unclosed `**it` at the end is held back by the kit's pace so raw `**` never flickers.
        const shownText = d.text === "Fixed: **it" ? "Fixed:" : d.text;
        expect(el.textContent).toContain(shownText);
        if (d.writing) {
          expect(el.querySelector(".message__actions")).toBeNull();
        } else {
          // Once its row takes its place, it is a real message with actions.
          expect(el.querySelector(".message__actions")).not.toBeNull();
        }
      });
      if (d.writing) {
        const el = main().querySelector(`[data-message="${d.id}"]`) as HTMLElement;
        fireEvent.contextMenu(el);
        expect(document.querySelector(".menu")).toBeNull();
      }
    }

    // Half-typed unclosed bold (`Fixed: **it`) never flashes `<strong>` or raw `**`.
    if (step.draws.some((d) => d.text === "Fixed: **it")) {
      const el = main().querySelector(`[data-message="written~k.2"]`)!;
      expect(el.querySelector("strong")).toBeNull();
      expect(el.textContent).not.toContain("**");
    }

    // Earlier rows before the last are never rendered again as the writing block grows.
    if (step.what === "it grows") {
      expect(seen.rows).toEqual(["written~k.1"]);
    }
  }
});

test("scrolled up stays put as a reply grows, and in-chat search ignores writing text", async () => {
  const { user } = await openApp("#/topic/t1", { before: () => live("c-long") });
  await waitFor(() => expect(rows().length).toBeGreaterThan(10));

  const scroller = main().querySelector(".chat__scroll") as HTMLDivElement;
  Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 400 });
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, value: 4000 });
  scroller.scrollTop = 1000;
  fireEvent.scroll(scroller);

  await pushText({ type: "reply_text", topic: "t1", reset: true, blocks: [{ block: "s.1", at: 0, text: "UniqueWritingToken" }] });
  await waitFor(() => expect(main().querySelector(`[data-message="written~s.1"]`)).toBeInTheDocument());
  expect(scroller.scrollTop).toBe(1000);

  await pushText({ type: "reply_text", topic: "t1", blocks: [{ block: "s.1", at: 18, text: " grows more" }] });
  await waitFor(() => expect(main().querySelector(`[data-message="written~s.1"]`)).toHaveTextContent("UniqueWritingToken grows more"));
  expect(scroller.scrollTop).toBe(1000);

  // In-chat search skips writing messages.
  await user.click(within(main()).getByRole("button", { name: "Search in chat" }));
  const input = await within(main()).findByRole("textbox", { name: "Search in chat" });
  await user.type(input, "UniqueWritingToken");
  expect(within(main()).queryByText(/1 of/)).toBeNull();
});

test("draws growing live text in a logged chat that has no live messages", async () => {
  const { store } = await openApp("#/topic/t1", { before: () => mock(`/log/live?topic=t1&chat=${CHAT}&clear=1`) });
  await waitFor(() => expect(rows().length).toBe(3));
  expect(store.state.messages.t1).toBeUndefined();
  await pushText({ type: "reply_text", topic: "t1", reset: true, blocks: [{ block: "z.1", at: 0, text: "All in" }] });
  await waitFor(() => expect(main().querySelector(`[data-message="written~z.1"]`)).toHaveTextContent("All in"));
  await pushText({ type: "reply_text", topic: "t1", blocks: [{ block: "z.1", at: 6, text: " the log." }] });
  await waitFor(() => expect(main().querySelector(`[data-message="written~z.1"]`)).toHaveTextContent("All in the log."));
});
