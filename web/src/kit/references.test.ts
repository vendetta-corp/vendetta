import { describe, expect, it } from "vitest";
import { isReference, linkedReference, parseReference, webLink, withoutReferenceLink } from "./references";

const hash = "69c1a6c47d33a90d320fe46e4b2c9105";
const anchor = "971c04ef6119d2da";

describe("references", () => {
  it("parses both link forms exactly as the protocol crate does", () => {
    expect(parseReference(`vendetta://conversation/${hash}`)).toEqual({ hash });
    expect(parseReference(`vendetta://conversation/${hash}/reply/${anchor}`)).toEqual({ hash, anchor });
    expect(parseReference(` VENDETTA://Conversation/${hash.toUpperCase()}/reply/${anchor} `)).toEqual({ hash, anchor });
    // A trailing slash and a query are read past.
    expect(parseReference(`vendetta://conversation/${hash}/`)).toEqual({ hash });
    expect(parseReference(`vendetta://conversation/${hash}/reply/${anchor}/?from=share`)).toEqual({ hash, anchor });
    for (const bad of [
      `vendetta://conversation/${hash.slice(1)}`,
      `vendetta://conversation/${hash}0`,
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
    expect(webLink({ hash, anchor }, "https://web/#/topic/t1", "h:8743")).toBe(`https://web/#/at/h:8743/conversation/${hash}/reply/${anchor}`);
  });
});
