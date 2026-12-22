// What a page's address asks to listen to, `#/voice`, `#/voice/<topic>` and `#/command`, against the mock endpoint:
// it starts once Vendetta has answered and the page is in sight, or not at all.
import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { type Opened, go, openApp, openPhoto, screen, waitFor } from "../test/app";

afterEach(() => vi.restoreAllMocks());

/** Runs `during` with the page hidden, as a tab opened behind others or a locked phone is; it is in sight again after. */
async function behindOthers(during: () => Promise<void>) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
  document.dispatchEvent(new Event("visibilitychange"));
  try {
    await during();
  } finally {
    Reflect.deleteProperty(document, "visibilityState");
  }
  document.dispatchEvent(new Event("visibilitychange"));
}

/** Takes Vendetta out of reach, until what it returns brings it back. */
function outOfReach(store: Opened["store"]) {
  const tries = vi.spyOn(store.session as unknown as { connect(): void }, "connect").mockImplementation(() => {});
  act(() => store.session!.down());
  return async () => {
    tries.mockRestore();
    act(() => store.session!.nudge());
    await waitFor(() => expect(store.isOnline).toBe(true));
  };
}

/** The time what was asked for has to start in is over. */
const tooLate = (store: Opened["store"]) => (store.asked!.until = Date.now() - 1);

const toast = () => document.querySelector(".toast");
const line = () => screen.queryByRole("region", { name: "Command line" });
/** Nothing listens, and nothing is left to start. */
const silent = (store: Opened["store"]) => {
  expect(store.asked).toBeUndefined();
  expect(store.command).toBeUndefined();
  expect(store.voiceMode).toBeUndefined();
};

test("voice links start voice mode with Master or a chat", async () => {
  const { user } = await openApp("#/tasks");
  go("#/voice");
  await waitFor(() => expect(document.querySelector(".voice-panel")).toHaveTextContent("Master"));
  await waitFor(() => expect(location.hash).toBe("#/tasks"));
  await user.keyboard("{Escape}");
  go("#/voice/t4");
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  await waitFor(() => expect(document.querySelector(".chat .voice-panel")).not.toBeNull());
});

test("a voice link the page opens with talks once the server has answered", async () => {
  await openApp("#/voice/t4");
  await waitFor(() => expect(document.querySelector(".chat .voice-panel")).not.toBeNull());
  expect(location.hash).toBe("#/topic/t4");
  expect(document.body).not.toHaveTextContent("Voice is off");
});

test("a voice link or command mode in a tab opened behind others listens once it is in sight", async () => {
  let app!: Opened;
  await behindOthers(async () => {
    app = await openApp("#/voice/t4");
    await waitFor(() => expect(app.store.isOnline && !!app.store.state.topics.t4).toBe(true));
    expect(app.store.voiceMode).toBeUndefined();
  });
  await waitFor(() => expect(document.querySelector(".chat .voice-panel")).not.toBeNull());
  act(() => app.store.endVoiceMode());
  await behindOthers(async () => {
    go("#/command");
    await waitFor(() => expect(app.store.asked?.command).toBe(true));
    expect(app.store.command).toBeUndefined();
  });
  await waitFor(() => expect(app.store.command).toBeDefined());
  expect(app.store.voiceMode).toBeDefined();
});

test("a voice link or command mode says when Vendetta can't be reached, and listens no more once it can", async () => {
  const { store } = await openApp("#/tasks");
  for (const link of ["#/voice", "#/command"]) {
    const back = outOfReach(store);
    go(link);
    await waitFor(() => expect(store.asked).toBeDefined());
    if (link === "#/command") await waitFor(() => expect(line()).toHaveTextContent("Connecting"));
    tooLate(store);
    await waitFor(() => expect(toast()).toHaveTextContent("Couldn't reach Vendetta to start listening"));
    await waitFor(() => expect(location.hash).toBe("#/tasks"));
    act(() => store.dismissToast());
    await back();
    silent(store);
  }
});

test("a tab looked at only after the time is up listens to nothing", async () => {
  const { store } = await openApp("#/tasks");
  for (const link of ["#/voice", "#/command"]) {
    await behindOthers(async () => {
      go(link);
      await waitFor(() => expect(store.asked).toBeDefined());
      tooLate(store);
    });
    await waitFor(() => expect(location.hash).toBe("#/tasks"));
    silent(store);
    expect(toast()).toBeNull();
  }
});

test("a waiting voice link starts no more once the owner starts or ends something", async () => {
  const { store } = await openApp("#/tasks");
  for (const own of [() => store.startVoiceMode("t4"), () => store.endVoiceMode()]) {
    const back = outOfReach(store);
    go("#/voice");
    await waitFor(() => expect(store.asked).toBeDefined());
    act(own);
    expect(store.asked).toBeUndefined();
    act(() => store.endVoiceMode());
    await back();
    silent(store);
  }
});

test("the Command screen is left while it waits for Vendetta, and nothing listens after", async () => {
  const { store, user } = await openApp("#/tasks");
  const ways: [string, () => unknown, string][] = [
    ["Escape", () => user.keyboard("{Escape}"), "#/tasks"],
    ["End", () => user.click(screen.getByRole("button", { name: /^End/ })), "#/tasks"],
    ["Master's chat", () => user.click(screen.getByRole("button", { name: "Master's chat" })), `#/topic/${store.masterTopic}`],
    ["another address", () => go("#/schedules"), "#/schedules"],
  ];
  for (const [way, leave, to] of ways) {
    go("#/tasks");
    await waitFor(() => expect(store.route.kind).toBe("tasks"));
    const back = outOfReach(store);
    go("#/command");
    await waitFor(() => expect(line(), way).toHaveTextContent("Connecting"));
    expect(line(), way).not.toHaveTextContent("Mute");
    await leave();
    await waitFor(() => expect(line(), way).toBeNull());
    expect(location.hash, way).toBe(to);
    await back();
    silent(store);
  }
});

test("command mode opened while Vendetta is out of reach listens once it answers", async () => {
  const { store } = await openApp("#/tasks");
  const back = outOfReach(store);
  go("#/command");
  await waitFor(() => expect(line()).toHaveTextContent("Connecting"));
  expect(store.voiceMode).toBeUndefined();
  await back();
  await waitFor(() => expect(line()).toHaveTextContent("Mute"));
  expect(store.command).toBeDefined();
  expect(store.asked).toBeUndefined();
});

test("what listens ends as command mode or another talk is asked for, though Vendetta is out of reach", async () => {
  const { store, user } = await openApp("#/topic/t4");
  for (const link of ["#/command", "#/voice/t3"]) {
    act(() => store.startVoiceMode("t4"));
    await waitFor(() => expect(store.voiceMode?.topic).toBe("t4"));
    const back = outOfReach(store);
    go(link);
    await waitFor(() => expect(store.asked).toBeDefined());
    expect(store.voiceMode).toBeUndefined();
    if (link === "#/command") {
      await waitFor(() => expect(line()).toHaveTextContent("Connecting"));
      await user.click(screen.getByRole("button", { name: /^End/ }));
      await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
      await back();
      silent(store);
    } else {
      await back();
      await waitFor(() => expect(store.voiceMode?.topic).toBe("t3"));
    }
  }
});

/** What can hide the page, opened; each returns what closes it. */
const covers: [string, () => Promise<() => void>][] = [
  [
    "a dialog",
    async () => {
      const dialog = document.body.appendChild(document.createElement("dialog"));
      dialog.showModal();
      return () => dialog.remove();
    },
  ],
  [
    "a photo",
    async () => {
      const { openMedia, closeMedia } = await import("../model/viewer");
      act(() => openPhoto(openMedia));
      await screen.findByRole("dialog", { name: "Photos and videos" });
      return () => act(closeMedia);
    },
  ],
];

test.each(covers)("a page beneath %s listens once it closes, or not at all when that takes too long", async (_, cover) => {
  const { store } = await openApp("#/tasks");
  for (const inTime of [true, false]) {
    const close = await cover();
    go("#/voice");
    await waitFor(() => expect(store.asked).toBeDefined());
    if (!inTime) {
      tooLate(store);
      await waitFor(() => expect(store.asked).toBeUndefined());
    }
    expect(store.voiceMode).toBeUndefined();
    expect(toast()).toBeNull();
    close();
    if (inTime) {
      await waitFor(() => expect(store.voiceMode).toBeDefined());
      act(() => store.endVoiceMode());
      // This page has no microphone.
      act(() => store.dismissToast());
    }
  }
  silent(store);
});

test("a voice link takes the place of a Command screen that still waits", async () => {
  const { store } = await openApp("#/tasks");
  const back = outOfReach(store);
  go("#/command");
  await waitFor(() => expect(line()).toHaveTextContent("Connecting"));
  go("#/voice");
  await waitFor(() => expect(location.hash).toBe("#/tasks"));
  expect(line()).toBeNull();
  await back();
  await waitFor(() => expect(document.querySelector(".voice-panel")).toHaveTextContent("Master"));
  expect(store.command).toBeUndefined();
});

test("a voice link to a chat that is not here talks to nobody", async () => {
  const { store } = await openApp("#/voice/t-nowhere");
  await waitFor(() => expect(store.asked).toBeUndefined());
  expect(store.voiceMode).toBeUndefined();
  expect(document.querySelector(".voice-panel")).toBeNull();
});
