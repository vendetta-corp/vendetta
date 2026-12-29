// Unit tests for PacedMarkdown / usePacedText: smooth rAF pacing, settled mid-reply
// blocks, finishing without jumps, reduced motion, background tab pause & catch-up,
// and zero idle timers.
import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Message } from "../kit/models";
import * as rust from "../kit/rust";
import { PacedMarkdown } from "./PacedMarkdown";

function msg(overrides: Partial<Message> = {}): Message {
  return {
    id: "written~b.1",
    topic: "t1",
    from: "agent",
    ts: 1000,
    kind: "text",
    text: "",
    format: "markdown",
    bold: [],
    buttons: [],
    replyPrompt: false,
    blobs: [],
    ...overrides,
  };
}

let rafQueue: Map<number, FrameRequestCallback>;
let nextRafId: number;
let nowMs: number;
let reducedMotionMatches = false;
let motionListeners: Set<() => void>;

beforeEach(() => {
  rafQueue = new Map();
  nextRafId = 1;
  nowMs = 1000;
  reducedMotionMatches = false;
  motionListeners = new Set();

  vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
    const id = nextRafId++;
    rafQueue.set(id, cb);
    return id;
  });
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
    rafQueue.delete(id);
  });
  vi.spyOn(window, "matchMedia").mockImplementation(
    (query: string) =>
      ({
        matches: query.includes("prefers-reduced-motion") ? reducedMotionMatches : false,
        media: query,
        onchange: null,
        addEventListener: (_: string, fn: () => void) => motionListeners.add(fn),
        removeEventListener: (_: string, fn: () => void) => motionListeners.delete(fn),
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => true,
      }) as unknown as MediaQueryList,
  );
});

afterEach(() => {
  vi.restoreAllMocks();
});

function stepFrame(dtMs = 16.67) {
  nowMs += dtMs;
  const entries = [...rafQueue.entries()];
  rafQueue.clear();
  act(() => {
    for (const [, cb] of entries) cb(nowMs);
  });
}

test("history and already-whole replies show immediately with no rAF timer", () => {
  const { container } = render(<PacedMarkdown message={msg({ id: "c.1", text: "Already whole reply.", writing: false })} />);
  expect(container.textContent).toBe("Already whole reply.");
  expect(rafQueue.size).toBe(0);
});

test("opening mid-reply shows settled text at once, then paces newly appended text", () => {
  const initial = "Already written before opening.";
  const { container, rerender } = render(
    <PacedMarkdown message={msg({ text: initial, writing: true, writingSettled: initial.length })} />,
  );
  // Initial settled text appears at once with no rAF.
  expect(container.textContent).toBe(initial);
  expect(rafQueue.size).toBe(0);

  // Appended text flows in over multiple frames.
  const full = initial + " Now new words arrive smoothly.";
  rerender(<PacedMarkdown message={msg({ text: full, writing: true, writingSettled: initial.length })} />);
  expect(rafQueue.size).toBe(1);

  const lengths: number[] = [];
  for (let i = 0; i < 40 && rafQueue.size > 0; i++) {
    stepFrame(16.67);
    lengths.push((container.textContent ?? "").length);
  }
  expect(lengths.length).toBeGreaterThan(3);
  expect(lengths[0]).toBeGreaterThan(initial.length);
  expect(lengths[0]).toBeLessThan(full.length);
  expect(container.textContent).toBe(full);
  // Stops scheduling rAF once caught up.
  expect(rafQueue.size).toBe(0);
});

test("finishing via writingDone or row replacement drains quickly without jumping", () => {
  const text = "Streaming reply that becomes whole before catching up completely.";
  const { container, rerender } = render(<PacedMarkdown message={msg({ text, writing: true, writingSettled: 0 })} />);
  stepFrame(16.67);
  const partialLen = (container.textContent ?? "").length;
  expect(partialLen).toBeGreaterThan(0);
  expect(partialLen).toBeLessThan(text.length);

  // Row arrives under the same ID (`writing` flips to false).
  rerender(<PacedMarkdown message={msg({ text, writing: false })} />);
  // Does not jump immediately to full length on the first frame.
  expect((container.textContent ?? "").length).toBe(partialLen);

  let frames = 0;
  while (rafQueue.size > 0 && frames < 20) {
    stepFrame(16.67);
    frames++;
  }
  expect(container.textContent).toBe(text);
  expect(frames).toBeGreaterThanOrEqual(2);
  expect(frames).toBeLessThanOrEqual(15);
  expect(rafQueue.size).toBe(0);
});

test("prefers-reduced-motion shows pieces immediately with no rAF", () => {
  reducedMotionMatches = true;
  const { container } = render(<PacedMarkdown message={msg({ text: "Instant text.", writing: true, writingSettled: 0 })} />);
  expect(container.textContent).toBe("Instant text.");
  expect(rafQueue.size).toBe(0);
});

test("background tab runs no timer and catches up immediately on return", () => {
  const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  const text = "Text that streams while the user switches tabs.";
  const { container } = render(<PacedMarkdown message={msg({ text, writing: true, writingSettled: 0 })} />);
  stepFrame(16.67);
  expect((container.textContent ?? "").length).toBeLessThan(text.length);
  expect(rafQueue.size).toBe(1);

  // Tab moves to background: timer stops.
  hidden.mockReturnValue("hidden");
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  expect(rafQueue.size).toBe(0);

  // Tab returns to foreground: catches up at once with no remaining timer.
  hidden.mockReturnValue("visible");
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  expect(container.textContent).toBe(text);
  expect(rafQueue.size).toBe(0);
});

test("waiting for text stops rAF, flushes after 500 ms if idle, and wakes on new text", () => {
  vi.useFakeTimers();
  try {
    // Case 1: held-back open bold stops rAF and flushes after 500 ms when nothing arrives.
    const { container, unmount } = render(
      <PacedMarkdown message={msg({ id: "written~w.1", text: "Hi **bo", writing: true, writingSettled: 0 })} />,
    );
    for (let i = 0; i < 10 && rafQueue.size > 0; i++) stepFrame(16.67);
    expect(container.textContent).toBe("Hi");
    expect(rafQueue.size).toBe(0);

    // After 400 ms still waiting with no rAF.
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(container.textContent).toBe("Hi");
    expect(rafQueue.size).toBe(0);

    // At 500 ms the fallback timer shows what was held back.
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(container.textContent).toBe("Hi **bo");
    expect(rafQueue.size).toBe(0);
    unmount();

    // Case 2: new text arriving before 500 ms wakes rAF immediately.
    const view2 = render(
      <PacedMarkdown message={msg({ id: "written~w.2", text: "Hi **bo", writing: true, writingSettled: 0 })} />,
    );
    for (let i = 0; i < 10 && rafQueue.size > 0; i++) stepFrame(16.67);
    expect(view2.container.textContent).toBe("Hi");
    expect(rafQueue.size).toBe(0);

    view2.rerender(
      <PacedMarkdown message={msg({ id: "written~w.2", text: "Hi **bold**!", writing: true, writingSettled: 0 })} />,
    );
    expect(rafQueue.size).toBe(1);
    for (let i = 0; i < 10 && rafQueue.size > 0; i++) stepFrame(16.67);
    expect(view2.container.textContent).toBe("Hi bold!");
    expect(rafQueue.size).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

test("paceFenceState is not called when rendering non-writing messages", () => {
  const spy = vi.spyOn(rust, "paceFenceState");
  const { rerender } = render(
    <PacedMarkdown message={msg({ id: "c.hist", text: "Line one\nLine two", writing: false })} />,
  );
  rerender(<PacedMarkdown message={msg({ id: "c.hist", text: "Line one\nLine two", writing: false })} />);
  expect(spy).not.toHaveBeenCalled();
});

test("background snap recomputes fence state so subsequent code lines pace as code", () => {
  const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  const start = "```rust\nlet a = 1;\n";
  const { container, rerender } = render(
    <PacedMarkdown message={msg({ id: "written~f.1", text: start, writing: true, writingSettled: 0 })} />,
  );
  stepFrame(16.67);

  // Snap while inside the open fence.
  hidden.mockReturnValue("hidden");
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  hidden.mockReturnValue("visible");
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  expect(container.textContent).toContain("let a = 1;");

  // Append a code line containing unclosed `**`: must flow immediately (not hold back as bold).
  const next = start + "let b = **x";
  rerender(<PacedMarkdown message={msg({ id: "written~f.1", text: next, writing: true, writingSettled: 0 })} />);
  for (let i = 0; i < 20 && rafQueue.size > 0; i++) stepFrame(16.67);
  expect(container.textContent).toContain("let b = **x");
});
