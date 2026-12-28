// What a row draws again by itself, its message as it was: a press that did nothing lets its card go, and what
// failed while offline is asked for again.
import { act, fireEvent, render, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { Message } from "../kit/models";
import { openApp } from "../test/app";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const buttons = [[{ text: "Allow once", data: "a:allow", role: "primary" }, { text: "Deny", data: "a:deny", role: "cancel" }]];

/** Presses a card's first button, which nothing answers: it can be pressed again after a while, and not before. */
async function pressedInVain(draw: () => Promise<React.ReactElement>) {
  const { store } = await openApp("#/");
  const press = vi.spyOn(store, "press").mockReturnValue(true);
  const element = await draw();
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const card = within(render(element).container);
  const allow = () => card.getByRole("button", { name: "Allow once" });
  const deny = () => card.getByRole("button", { name: "Deny" });
  for (const times of [1, 2]) {
    fireEvent.click(allow());
    expect(press).toHaveBeenCalledTimes(times);
    act(() => void vi.advanceTimersByTime(7900));
    expect(allow()).toBeDisabled();
    expect(deny()).toBeDisabled();
    act(() => void vi.advanceTimersByTime(200));
    expect(allow()).toBeEnabled();
    expect(deny()).toBeEnabled();
  }
  // Not sent at all, it holds nothing.
  press.mockReturnValue(false);
  fireEvent.click(allow());
  expect(allow()).toBeEnabled();
}

test("an approval whose press did nothing takes another", () =>
  pressedInVain(async () => {
    const [{ ApprovalCard }, { cardOf }] = await Promise.all([import("./ApprovalCard"), import("../kit/approval")]);
    const message = { id: "1", topic: "t3", buttons, approval: { tool: "Bash", code: "ls" } } as unknown as Message;
    return <ApprovalCard card={cardOf(message.approval)!} message={message} buttons />;
  }));

test("a row of buttons whose press did nothing takes another", () =>
  pressedInVain(async () => {
    const { ChoiceButtons } = await import("./QuestionCard");
    return <ChoiceButtons message={{ id: "1", topic: "t3", buttons } as unknown as Message} />;
  }));

test("a video's poster that failed offline is asked for again online, and one no longer kept says so", async () => {
  const { store } = await openApp("#/");
  const { VideoTile } = await import("./Video");
  let isOnline = false;
  vi.spyOn(store, "isOnline", "get").mockImplementation(() => isOnline);
  const grant = vi.spyOn(store.media, "grant").mockResolvedValue({ kind: "refused", message: "Offline" });
  const blob = { id: "m-poster", mime: "video/mp4", size: 5, durationMs: 1000 } as unknown as Parameters<typeof VideoTile>[0]["blob"];
  const tile = render(<VideoTile blob={blob} inline={false} />);
  await vi.waitFor(() => expect(grant).toHaveBeenCalledTimes(1));
  isOnline = true;
  await act(async () => store.changed());
  await vi.waitFor(() => expect(grant).toHaveBeenCalledTimes(2));
  expect(tile.container).not.toHaveTextContent("no longer kept");
  vi.spyOn(store.media, "held").mockReturnValue({ kind: "gone", message: "" });
  await act(async () => store.changed());
  expect(tile.container.querySelector(".video-tile")).toHaveClass("is-gone");
});

test("subtitles that failed offline are asked for again online", async () => {
  const { store } = await openApp("#/");
  const { Captions } = await import("./Captions");
  let isOnline = false;
  vi.spyOn(store, "isOnline", "get").mockImplementation(() => isOnline);
  const load = vi.spyOn(store.subtitles, "load").mockResolvedValue(undefined);
  const track = { id: "s-1", label: "Narration", cues: 2 } as unknown as NonNullable<Parameters<typeof Captions>[0]["video"]["subtitles"]>[number];
  const video = { id: "m-1", subtitles: [track] };
  store.subtitles.choose(video, track);
  render(<Captions video={video} ms={0} />);
  expect(load).toHaveBeenCalledTimes(1);
  isOnline = true;
  await act(async () => store.changed());
  expect(load).toHaveBeenCalledTimes(2);
});
