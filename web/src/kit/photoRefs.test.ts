import { describe, expect, it } from "vitest";
import { photoLink, photoMention, photoName, photoNumbers, photoOutgoing, photoRefs, photoRemoved } from "./mentions";
import { mentionShown } from "./rust";
import { markdownHtml, parseMarkdown, writeMarkdown } from "./richText";

const photo = { kind: "photo" };
const file = { kind: "document" };

describe("a message's own photos named with @Photo N", () => {
  it("are numbered by their place among all its attachments", () => {
    expect(photoName(2)).toBe("Photo 2");
    expect(photoNumbers([file, photo, { kind: "video" }, photo])).toEqual([2, 4]);
    expect(photoMention(2)).toEqual({ kind: "photo", id: "2", name: "Photo 2", details: [] });
  });

  it("show as chips while the message goes, as the server's copy will", () => {
    const text = photoOutgoing("See @Photo 2", [{ kind: "agent", id: "t1" }, { kind: "photo", id: "2" }], 2);
    expect(text).toBe("See @Photo 2\n\nMuxscope references:\n- @Photo 2: album member 2, a photo attached to this message");
    const shown = JSON.parse(mentionShown(text)!) as { text: string; mentions: { link: string }[] };
    expect(shown.text).toBe("See @Photo 2");
    expect(shown.mentions.map((m) => m.link)).toEqual(["muxscope://photo/2"]);
    expect(photoOutgoing("plain", [], 0)).toBe("plain");
  });

  it("go as photo mentions for what the text still names, photos only", () => {
    const attachments = [file, photo, photo];
    expect(photoRefs("Compare @Photo 3 with @Photo 2, not @Photo 1 or @Photo 30", attachments)).toEqual([
      { kind: "photo", id: "2" },
      { kind: "photo", id: "3" },
    ]);
    expect(photoRefs("@Photo 1", [])).toEqual([]);
    expect(photoRefs("no names", attachments)).toEqual([]);
  });

  it("follow a removed attachment: its own go and later ones move down", () => {
    expect(photoRemoved("@Photo 1 beside @Photo 2 and @Photo 3", 2)).toBe("@Photo 1 beside and @Photo 2");
    expect(photoRemoved("see @Photo 1", 1)).toBe("see ");
    expect(photoRemoved("@Photo 2", 3)).toBe("@Photo 2");
  });

  it("open the photo their link names", () => {
    expect(photoLink("muxscope://photo/3")).toBe(3);
    expect(photoLink("muxscope://photo/0")).toBeUndefined();
    expect(photoLink("muxscope://photo/x")).toBeUndefined();
    expect(photoLink("muxscope://task/3")).toBeUndefined();
  });

  it("show as chips in the editor and read back as the text they are", () => {
    expect(markdownHtml("Circle @Photo 2 and **@Photo 10**")).toBe(
      '<div>Circle <span class="photo-ref" contenteditable="false">@Photo 2</span> and <strong><span class="photo-ref" contenteditable="false">@Photo 10</span></strong></div>',
    );
    // Not inside code or links, nor a longer word.
    expect(markdownHtml("`@Photo 1` [@Photo 2](https://x.dev) a@Photo 3")).not.toContain("photo-ref");
    expect(writeMarkdown(parseMarkdown("Circle @Photo 2 "))).toBe("Circle @Photo 2 ");
  });
});
