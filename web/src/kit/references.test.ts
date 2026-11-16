import { describe, expect, it } from "vitest";
import type { Message } from "./models";
import { anchored, isReference, linkedReference, parseReference, parseRefs, refTopic, webLink, withoutReferenceLink } from "./references";

const hash = "69c1a6c47d33a90d320fe46e4b2c9105";
const anchor = "971c04ef6119d2da";

function message(id: string, anchor?: string): Message {
  return { id, from: "agent", ts: 0, kind: "text", text: "", format: "markdown", bold: [], buttons: [], replyPrompt: false, blobs: [], ...(anchor ? { anchor } : {}) };
}

describe("references", () => {
  it("parses both link forms exactly as the protocol crate does", () => {
    expect(parseReference(`vendetta://conversation/${hash}`)).toEqual({ hash });
    expect(parseReference(`vendetta://conversation/${hash}/reply/${anchor}`)).toEqual({ hash, anchor });
    expect(parseReference(` VENDETTA://Conversation/${hash.toUpperCase()}/reply/${anchor} `)).toEqual({ hash, anchor });
    for (const bad of [
      `vendetta://conversation/${hash.slice(1)}`,
      `vendetta://conversation/${hash}0`,
      `vendetta://conversation/${hash}/`,
      `vendetta://conversation/${hash}/reply/${anchor.slice(1)}`,
      `vendetta://conversation/${hash}/answer/${anchor}`,
      `https://example.com/?conversation=${hash}`,
    ]) {
      expect(parseReference(bad), bad).toBeUndefined();
      expect(isReference(bad)).toBe(false);
    }
  });

  it("reads and drops the web client's deep link", () => {
    expect(linkedReference(`?conversation=${hash}&reply=${anchor}`)).toEqual({ hash, anchor });
    expect(linkedReference(`?conversation=${hash.toUpperCase()}`)).toEqual({ hash });
    expect(linkedReference(`?conversation=${hash}&reply=nope`)).toEqual({ hash });
    expect(linkedReference("?conversation=abc")).toBeUndefined();
    expect(linkedReference("?page=plan")).toBeUndefined();
    expect(withoutReferenceLink(`https://h:8743/?conversation=${hash}&reply=${anchor}&page=x#/topic/t1`)).toBe("/?page=x#/topic/t1");
    expect(webLink({ hash, anchor }, "https://h:8743/?page=x#/topic/t1")).toBe(`https://h:8743/?conversation=${hash}&reply=${anchor}`);
    expect(webLink({ hash }, "http://localhost:5180/")).toBe(`http://localhost:5180/?conversation=${hash}`);
  });

  it("finds the chat a message's refs name and the newest reply with an anchor", () => {
    const link = `vendetta://conversation/${hash}/reply/${anchor}`;
    const refs = parseRefs([{ link, topic: "t1", anchor }, { link: "https://example.com" }, { link: `vendetta://conversation/${"0".repeat(32)}` }]);
    expect(refs).toEqual([{ link, topic: "t1", anchor }, { link: `vendetta://conversation/${"0".repeat(32)}` }]);
    expect(refTopic(refs, link)).toBe("t1");
    // Another link to the same chat finds it too.
    expect(refTopic(refs, `vendetta://conversation/${hash}`)).toBe("t1");
    expect(refTopic(refs, `vendetta://conversation/${"0".repeat(32)}`)).toBeUndefined();
    expect(parseRefs([])).toBeUndefined();
    expect(anchored([message("1", anchor), message("2"), message("3", anchor), message("4")], anchor)?.id).toBe("3");
    expect(anchored([message("1")], anchor)).toBeUndefined();
  });
});
