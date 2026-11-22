import { describe, expect, it } from "vitest";
import { ambiguousText, approvalSubject, matchWord } from "./words";

describe("words that always work", () => {
  it("match a whole short utterance, punctuation and fillers aside", () => {
    expect(matchWord("Mute.")).toEqual({ word: "mute", rest: "" });
    expect(matchWord("okay, unmute")).toEqual({ word: "unmute", rest: "" });
    expect(matchWord("Repeat that, please")).toEqual({ word: "repeat", rest: "" });
    expect(matchWord("Stop!")).toEqual({ word: "stop", rest: "" });
    expect(matchWord("end command mode")).toEqual({ word: "end", rest: "" });
    expect(matchWord("Cancel")).toEqual({ word: "cancel", rest: "" });
    expect(matchWord("Allow.")).toEqual({ word: "allow", rest: "" });
    expect(matchWord("approve it")).toEqual({ word: "allow", rest: "" });
    expect(matchWord("Deny")).toEqual({ word: "deny", rest: "" });
  });

  it("take the agent named after allow or deny", () => {
    expect(matchWord("Allow release notes")).toEqual({ word: "allow", rest: "release notes" });
    expect(matchWord("deny for deploy staging")).toEqual({ word: "deny", rest: "deploy staging" });
  });

  it("leave everything else to the Master, what's new included", () => {
    expect(matchWord("What's new?")).toBeUndefined();
    expect(matchWord("stop the deploy agent and tell it to wait for me")).toBeUndefined();
    expect(matchWord("allow me to explain what I want from the release notes agent today")).toBeUndefined();
    expect(matchWord("tell it to stop")).toBeUndefined();
    expect(matchWord("")).toBeUndefined();
    expect(matchWord("muted")).toBeUndefined();
  });
});

const release = { topic: "t3", message: "m3", title: "Release notes" };
const deploy = { topic: "t4", message: "m4", title: "Deploy staging" };

describe("the approval allow or deny answers", () => {
  it("is the only one", () => {
    expect(approvalSubject([release], undefined)).toEqual({ kind: "one", card: release });
  });

  it("is the open agent column's, among several", () => {
    expect(approvalSubject([deploy, release], "t3")).toEqual({ kind: "one", card: release });
  });

  it("is the one named", () => {
    expect(approvalSubject([deploy, release], undefined, "release notes")).toEqual({ kind: "one", card: release });
    expect(approvalSubject([deploy, release], "t3", "deploy")).toEqual({ kind: "one", card: deploy });
  });

  it("is none of several otherwise: which wait is said, nothing is answered", () => {
    const subject = approvalSubject([deploy, release], "t9");
    expect(subject).toEqual({ kind: "ambiguous", cards: [deploy, release] });
    expect(ambiguousText([deploy, release])).toBe("2 approvals wait: Deploy staging and Release notes. Say allow or deny with the agent's name, or open its chat.");
    expect(approvalSubject([deploy, release], undefined, "photos")).toEqual({ kind: "ambiguous", cards: [deploy, release] });
    // Two in the open column are as ambiguous.
    const second = { ...release, message: "m3b" };
    expect(approvalSubject([second, release, deploy], "t3")).toEqual({ kind: "ambiguous", cards: [second, release] });
  });

  it("is nothing when none waits", () => {
    expect(approvalSubject([], "t3")).toEqual({ kind: "none" });
  });
});
