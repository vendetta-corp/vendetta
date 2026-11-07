import { describe, expect, it } from "vitest";
import { ACTION_WIDTH, PULL_TRIGGER, armed, daySwipe, moved, pullDistance, replies, replyOffset, settle, slotAt, swipeOffset } from "./touch";

const both = { leading: true, trailing: true };
const none = { leading: false, trailing: false };

describe("reply swipe", () => {
  it("replies past 60 to the right while staying level", () => {
    expect(replies(61, 0)).toBe(true);
    expect(replies(60, 0)).toBe(false);
    expect(replies(80, 39)).toBe(true);
    expect(replies(80, -40)).toBe(false);
    expect(replies(-80, 0)).toBe(false);
  });
  it("follows the finger, then barely", () => {
    expect(replyOffset(-20)).toBe(0);
    expect(replyOffset(50)).toBe(50);
    expect(replyOffset(172)).toBeCloseTo(72 + 15);
  });
});

describe("swipe actions", () => {
  it("never moves toward an edge without actions", () => {
    expect(swipeOffset(0, 50, 0, 2, both)).toBe(0);
    expect(swipeOffset(0, -50, 1, 0, both)).toBe(0);
  });
  it("follows the finger, resisting past the actions without a full swipe", () => {
    expect(swipeOffset(0, -100, 0, 2, both)).toBe(-100);
    expect(swipeOffset(0, -300, 0, 2, both)).toBe(-300);
    const resisted = swipeOffset(0, -300, 0, 2, none);
    expect(resisted).toBeLessThan(-2 * ACTION_WIDTH);
    expect(resisted).toBeGreaterThan(-2 * ACTION_WIDTH - 40);
  });
  it("starts from an open row", () => {
    expect(swipeOffset(-144, 40, 0, 2, both)).toBe(-104);
    expect(swipeOffset(-144, 200, 1, 2, both)).toBe(56);
  });
  it("runs the first action past most of the row", () => {
    expect(armed(-250, 390, 2, true)).toBe(true);
    expect(armed(-200, 390, 2, true)).toBe(false);
    expect(armed(-250, 390, 2, false)).toBe(false);
    // Many actions need a swipe past them all.
    expect(armed(-300, 390, 4, true)).toBe(false);
    expect(armed(-330, 390, 4, true)).toBe(true);
    expect(settle(-300, 0, 390, 0, 2, both)).toEqual({ kind: "run", edge: "trailing" });
    expect(settle(300, 0, 390, 1, 0, both)).toEqual({ kind: "run", edge: "leading" });
  });
  it("opens past half its actions or on an outward flick, else closes", () => {
    expect(settle(-80, 0, 390, 0, 2, both)).toEqual({ kind: "open", offset: -144 });
    expect(settle(-60, 0, 390, 0, 2, both)).toEqual({ kind: "close" });
    expect(settle(-30, -0.8, 390, 0, 2, both)).toEqual({ kind: "open", offset: -144 });
    expect(settle(-130, 0.8, 390, 0, 2, both)).toEqual({ kind: "close" });
    expect(settle(40, 0, 390, 1, 0, both)).toEqual({ kind: "open", offset: 72 });
    expect(settle(0, 0, 390, 1, 1, both)).toEqual({ kind: "close" });
  });
});

describe("pull to refresh", () => {
  it("shows half the pull, resisting past the trigger", () => {
    expect(pullDistance(-10)).toBe(0);
    expect(pullDistance(100)).toBe(50);
    expect(pullDistance(2 * PULL_TRIGGER + 2)).toBeGreaterThan(PULL_TRIGGER);
    expect(pullDistance(1000)).toBeLessThan(PULL_TRIGGER + 48);
  });
});

describe("calendar swipe", () => {
  it("moves a day for a mostly level swipe of 40 or more", () => {
    expect(daySwipe(-60, 10)).toBe(1);
    expect(daySwipe(60, -10)).toBe(-1);
    expect(daySwipe(30, 0)).toBe(0);
    expect(daySwipe(60, 31)).toBe(0);
    expect(daySwipe(0, 100)).toBe(0);
  });
});

describe("reordering", () => {
  it("moves an item", () => {
    expect(moved(["a", "b", "c"], 0, 2)).toEqual(["b", "c", "a"]);
    expect(moved(["a", "b", "c"], 2, 0)).toEqual(["c", "a", "b"]);
    expect(moved(["a", "b", "c"], 1, 1)).toEqual(["a", "b", "c"]);
    expect(moved(["a", "b"], 5, 0)).toEqual(["a", "b"]);
  });
  it("finds the slot a dragged row takes", () => {
    const middles = [20, 60, 100];
    expect(slotAt(10, middles, 2)).toBe(0);
    expect(slotAt(70, middles, 0)).toBe(1);
    expect(slotAt(120, middles, 0)).toBe(2);
    expect(slotAt(50, middles, 1)).toBe(1);
  });
});
