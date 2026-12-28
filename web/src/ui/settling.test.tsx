// A chat settling as it opens follows its end, unless the reader went elsewhere meanwhile. A row
// they opened by then: e2e/scroll-hold.spec.ts.
import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { all, openApp, screen, waitFor } from "../test/app";

afterEach(() => void vi.restoreAllMocks());

test("a reader who scrolls up as the chat opens is not taken back to its end, though their scroll is told late", async () => {
  await openApp("#/topic/t5");
  const size = (px: number) => function (this: Element) { return this.classList.contains("chat__scroll") ? px : 0; };
  vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(size(5000));
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(size(500));
  const opened = async (topic: string, name: string) => {
    act(() => void (location.hash = `#/topic/${topic}`));
    const chat = await waitFor(() => screen.getByRole("main", { name }));
    return chat.querySelector<HTMLElement>(".chat__scroll")!;
  };
  /** The last time the end is followed as a chat opens, and a little. */
  // sleep-ok: a chat follows its end by timers until 800 ms after it opens, and one that rightly moves nothing tells nobody.
  const settled = () => act(() => new Promise<void>((done) => setTimeout(done, 1000)));

  // Left alone, one that grew stands at its end.
  let box = await opened("t4", "Checkout copy");
  expect(all(".chat__scroll [data-message]").length).toBeGreaterThan(0);
  await settled();
  expect(box.scrollTop).toBe(5000);

  await opened("t5", "Product photos");
  box = await opened("t4", "Checkout copy");
  expect(box.scrollTop).toBe(5000);
  // No event tells it: the browser's comes with its next frame, which may be after.
  box.scrollTop = 1000;
  await settled();
  expect(box.scrollTop).toBe(1000);
}, 30_000);
