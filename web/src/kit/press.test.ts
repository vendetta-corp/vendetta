import { describe, expect, test } from "vitest";
import { HOLD_MS, MENU_WIDTH, afterMove, afterTime, belowButton, slop } from "./press";

describe("a press", () => {
  test("held still for half a second is a hold", () => {
    expect(afterTime("down", HOLD_MS - 1)).toBe("down");
    expect(afterTime("down", HOLD_MS)).toBe("held");
    expect(HOLD_MS).toBe(500);
  });

  test("that wanders a few pixels first is a drag, and never becomes a hold", () => {
    expect(afterMove("down", 3, 0, slop("mouse"))).toBe("down");
    expect(afterMove("down", 3, 3, slop("mouse"))).toBe("moving");
    expect(afterTime("moving", HOLD_MS * 4)).toBe("moving");
  });

  test("once held, moving does not make it a drag", () => {
    expect(afterMove("held", 400, 300, slop("mouse"))).toBe("held");
    expect(afterTime("held", HOLD_MS * 4)).toBe("held");
  });

  test("a finger may shake more than a mouse or a pen", () => {
    expect(slop("mouse")).toBe(4);
    expect(slop("pen")).toBe(4);
    expect(slop("touch")).toBe(10);
    expect(afterMove("down", 6, 6, slop("touch"))).toBe("down");
    expect(afterMove("down", 6, 6, slop("pen"))).toBe("moving");
  });
});

describe("menus", () => {
  test("a menu from a button opens just below it, ending near its right edge", () => {
    expect(belowButton({ right: 600, bottom: 100 })).toEqual({ x: 600 - MENU_WIDTH, y: 106 });
  });
});
