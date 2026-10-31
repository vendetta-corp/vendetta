import { describe, expect, test } from "vitest";
import { HOLD_MS, MENU_WIDTH, afterMove, afterTime, belowButton, menuKey, slop } from "./press";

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

describe("menu keys", () => {
  const key = (k: string, mods: Partial<{ shiftKey: boolean; ctrlKey: boolean; altKey: boolean; metaKey: boolean }> = {}) => ({ key: k, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, ...mods });

  test("the menu key and Shift+F10 open a context menu", () => {
    expect(menuKey(key("ContextMenu"))).toBe(true);
    expect(menuKey(key("F10", { shiftKey: true }))).toBe(true);
  });

  test("F10 alone, other modifiers, and other keys do not", () => {
    expect(menuKey(key("F10"))).toBe(false);
    expect(menuKey(key("F10", { shiftKey: true, ctrlKey: true }))).toBe(false);
    expect(menuKey(key("ContextMenu", { altKey: true }))).toBe(false);
    expect(menuKey(key("ContextMenu", { metaKey: true }))).toBe(false);
    expect(menuKey(key("Enter", { shiftKey: true }))).toBe(false);
  });

  test("a menu from a button opens just below it, ending near its right edge", () => {
    expect(belowButton({ right: 600, bottom: 100 })).toEqual({ x: 600 - MENU_WIDTH, y: 106 });
  });
});
