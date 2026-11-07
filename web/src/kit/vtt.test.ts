import { describe, expect, it } from "vitest";
import { before, captionText, parseVtt, showing, trackTitle, tracks } from "./vtt";

/** What Muxscope keeps for fixtures/media/tiny.narration.srt. */
const narration = `WEBVTT

1
00:00:00.000 --> 00:00:00.300
Most people never drove one.

2
00:00:00.300 --> 00:00:00.650
Scroll the comments
on any post.

3
00:00:00.650 --> 00:00:01.000
Tom &amp; Jerry &lt;3
`;

const onscreenFile = Object.values(import.meta.glob<string>("../../../fixtures/media/tiny.onscreen.vtt", { eager: true, query: "?raw", import: "default" }))[0];

describe("WebVTT", () => {
  it("parses the normalized track", () => {
    const cues = parseVtt(narration)!;
    expect(cues).toEqual([
      { number: 1, startMs: 0, endMs: 300, text: "Most people never drove one." },
      { number: 2, startMs: 300, endMs: 650, text: "Scroll the comments\non any post." },
      { number: 3, startMs: 650, endMs: 1000, text: "Tom & Jerry <3" },
    ]);
    expect(showing(cues, 300).map((c) => c.number)).toEqual([2]);
    expect(before(cues, 700)).toBe(3);
    expect(before(cues, 0)).toBe(1);
    expect(before([], 0)).toBe(0);
  });

  it("reads an agent's own WebVTT leniently", () => {
    const cues = parseVtt(onscreenFile)!;
    // The NOTE goes, ids and settings go, tags go; cues number by place.
    expect(cues.map((c) => c.text)).toEqual(["50% OFF", "Only today", "Link in bio"]);
    expect(cues.map((c) => c.number)).toEqual([1, 2, 3]);
    expect([cues[0].startMs, cues[0].endMs, cues[2].startMs]).toEqual([0, 400, 700]);
    // Overlapping cues both show, a line each.
    expect(showing(cues, 300).map((c) => c.number)).toEqual([1, 2]);
    expect(captionText(cues, 300)).toBe("50% OFF\nOnly today");
    expect(captionText(cues, 1000)).toBeUndefined();
  });

  it("takes a BOM and CRLF, and refuses what is not WebVTT", () => {
    expect(parseVtt("﻿WEBVTT\r\n\r\n00:01.000 --> 00:02.500\r\n<i>Hi</i>  \r\n")).toEqual([{ number: 1, startMs: 1000, endMs: 2500, text: "Hi" }]);
    expect(parseVtt("1\n00:00:00,000 --> 00:00:01,000\nSRT\n")).toBeUndefined();
    expect(parseVtt("WEBVTT\n\nbroken --> times\nx\n")).toEqual([]);
    expect(parseVtt("WEBVTT\n\n00:01.00 --> 00:02.000\nshort ms\n")).toEqual([]);
  });

  it("lists a video's kept tracks once each, titled with their language", () => {
    const n = { id: "m-n", file_name: "a.narration.srt", role: "narration" as const, label: "Narration", cues: 3 };
    const video = { subtitles: [n, { ...n, file_name: "b.narration.srt" }, { id: "m-g", file_name: "a.bg.srt", role: "subtitles" as const, label: "Subtitles", language: "bg", cues: 0 }, { id: "m-o", file_name: "a.onscreen.vtt", role: "onscreen" as const, label: "On-screen text", language: "en", cues: 2 }] };
    expect(tracks(video).map((t) => t.file_name)).toEqual(["a.narration.srt", "a.onscreen.vtt"]);
    expect(tracks(video).map(trackTitle)).toEqual(["Narration", "On-screen text · EN"]);
    expect(tracks(undefined)).toEqual([]);
  });
});
