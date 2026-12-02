// A chat opens on its newest messages holding about two screens of text, and grows a few screens at a time.
import { describe, expect, it } from "vitest";
import type { Message } from "../kit/models";
import { GROWING_TEXT, OPENING_TEXT, filling } from "./opening";

const message = (text: string) => ({ text }) as Message;

describe("filling", () => {
  it("opens on about two screens of the newest text, at least two messages", () => {
    const long = "A long Markdown reply. ".repeat(90);
    const chat = Array.from({ length: 100 }, (_, n) => message(n % 2 === 0 ? "Go on." : long));
    expect(filling(chat, 0, OPENING_TEXT)).toBe(3);
    expect(filling(chat, 3, GROWING_TEXT)).toBe(8);
    const short = Array.from({ length: 100 }, () => message("ok"));
    expect(filling(short, 0, OPENING_TEXT)).toBe(15);
    expect(filling(short.slice(0, 1), 0, OPENING_TEXT)).toBe(2);
  });
});
