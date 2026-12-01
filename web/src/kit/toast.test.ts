import { describe, expect, it } from "vitest";
import * as chat from "./chatState";

describe("toast frames", () => {
  it("say a press that did nothing as a warning, and anything else plainly", () => {
    const [, refused] = chat.apply(chat.emptyState(), { type: "toast", text: "Nothing was sent.", warning: true });
    expect(refused).toEqual([{ type: "toast", text: "Nothing was sent.", warning: true }]);
    const [, said] = chat.apply(chat.emptyState(), { type: "toast", text: "Allowed" });
    expect(said).toEqual([{ type: "toast", text: "Allowed" }]);
  });
});
