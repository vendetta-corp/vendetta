import { describe, expect, it } from "vitest";
import {
  PHOTO_COLORS,
  PHOTO_WIDTHS,
  type Shape,
  UNDO_LIMIT,
  arrowHead,
  changed,
  colorName,
  cropClamped,
  cropPixels,
  cropped,
  fitted,
  history,
  normalized,
  redone,
  rotated,
  sentSize,
  span,
  tiny,
  undone,
  widthName,
} from "./photoEdit";

const pen = (points: [number, number][], width = 0.01): Shape => ({ kind: "pen", color: "#FF3B30", width, points });

describe("a photo's edits", () => {
  it("offer the kit's colours and widths, named", () => {
    expect(PHOTO_COLORS[0]).toBe("#FF3B30");
    expect(PHOTO_COLORS.map(colorName)).toEqual(["Red", "Yellow", "Green", "Blue", "White", "Black"]);
    expect(PHOTO_WIDTHS).toEqual([0.006, 0.012, 0.024]);
    expect(PHOTO_WIDTHS.map(widthName)).toEqual(["Thin", "Medium", "Thick"]);
  });

  it("turn with the picture and keep their place through a crop", () => {
    const shapes = [pen([[0, 0], [0.25, 1]]), { kind: "text" as const, color: "#FFFFFF", width: 0.05, points: [[0.1, 0.2]] as [number, number][], text: "here" }];
    const turned = rotated(shapes);
    expect(turned[0].points).toEqual([[1, 0], [0, 0.25]]);
    expect(turned[1]).toMatchObject({ kind: "text", text: "here", points: [[0.8, 0.1]] });
    // A 2:1 picture cropped to its right half keeps a point where it was on the picture.
    const kept = cropped([pen([[0.75, 0.5]])], { x: 0.5, y: 0, w: 0.5, h: 1 }, 2);
    expect(kept[0].points).toEqual([[0.5, 0.5]]);
    expect(kept[0].width).toBeCloseTo(0.01);
    expect(cropped([pen([[0, 0]])], { x: 0, y: 0, w: 0.5, h: 0.5 }, 1)[0].width).toBeCloseTo(0.02);
    expect(cropClamped({ x: 0.9, y: -1, w: 0.01, h: 3 })).toEqual({ x: 0.9, y: 0, w: 0.05, h: 1 });
  });

  it("put an arrow's head at its tip, along its line", () => {
    const [tip, left, right, base] = arrowHead([0, 0], [100, 0], 4);
    expect(tip).toEqual([100, 0]);
    expect(base[0]).toBeCloseTo(82);
    expect(left[1]).toBeCloseTo(9);
    expect(right[1]).toBeCloseTo(-9);
  });

  it("fit the picture to the screen and read pointers onto it", () => {
    expect(fitted({ w: 400, h: 200 }, { w: 300, h: 300 })).toEqual({ w: 300, h: 150 });
    expect(fitted({ w: 0, h: 200 }, { w: 300, h: 300 })).toEqual({ w: 0, h: 0 });
    expect(normalized(150, 75, { w: 300, h: 150 })).toEqual([0.5, 0.5]);
    expect(normalized(-5, 400, { w: 300, h: 150 })).toEqual([0, 1]);
    expect(span([0.75, 0.25], [0.25, 0.5])).toEqual({ x: 0.25, y: 0.25, w: 0.5, h: 0.25 });
    expect(tiny({ ...pen([[0, 0], [0.01, 0]]), kind: "rect" }, { w: 300, h: 300 })).toBe(true);
    expect(tiny({ ...pen([[0, 0], [0.1, 0]]), kind: "rect" }, { w: 300, h: 300 })).toBe(false);
  });

  it("crop and go in whole pixels, at most 2560 on the long side", () => {
    expect(cropPixels({ x: 0.25, y: 0, w: 0.5, h: 1 }, 400, 300)).toEqual({ x: 100, y: 0, w: 200, h: 300 });
    // A crop past the edge is brought back inside the picture.
    expect(cropPixels({ x: 0.9, y: 0.9, w: 0.5, h: 0.5 }, 10, 10)).toEqual({ x: 5, y: 5, w: 5, h: 5 });
    expect(sentSize(5120, 2000)).toEqual({ w: 2560, h: 1000 });
    expect(sentSize(40, 30)).toEqual({ w: 40, h: 30 });
  });

  it("undo and redo through the last thirty", () => {
    let h = history(0);
    expect(undone(h)).toBe(h);
    h = changed(changed(h, 1), 2);
    h = undone(h);
    expect(h.now).toBe(1);
    h = redone(h);
    expect(h.now).toBe(2);
    expect(redone(h)).toBe(h);
    // A change after an undo drops what Redo had.
    h = changed(undone(h), 3);
    expect([h.now, h.future]).toEqual([3, []]);
    for (let i = 0; i < 40; i++) h = changed(h, 10 + i);
    expect(h.past).toHaveLength(UNDO_LIMIT);
  });
});
