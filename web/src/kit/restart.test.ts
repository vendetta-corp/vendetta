// Restart as the kit words it: the update label and when a refusal offers restarting anyway.
import { describe, expect, it } from "vitest";
import { forceRestartPrompt, restartOffersForce, updateLabel } from "./restart";

describe("restart", () => {
  it("names the running version where known", () => {
    expect(updateLabel("Claude", "2.1.330")).toBe("Claude 2.1.330 · update available");
    expect(updateLabel("Codex")).toBe("Codex · update available");
  });

  it("offers restarting anyway only for a busy refusal", () => {
    expect(restartOffersForce("busy: It is in a turn")).toBe(true);
    expect(restartOffersForce("gone: It is no longer running")).toBe(false);
    expect(forceRestartPrompt()).toBe("It is working or waiting on a question. Restart it anyway? Its current turn stops.");
  });
});
