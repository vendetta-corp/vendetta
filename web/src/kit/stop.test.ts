// The chat's Stop control as the kit words it: Stop, Stopping with its time, then Force stop.
import { describe, expect, it } from "vitest";
import { stopControl } from "./stop";

describe("a chat's Stop control", () => {
  it("is Stop until a Stop is outlived, then Stopping with its time, then Force stop", () => {
    expect(stopControl(undefined, 5_000)).toEqual({ phase: "stop", label: "Stop", action: "stop", destructive: false });
    expect(stopControl(1_000, 8_400)).toEqual({ phase: "stopping", label: "Stopping 0:07", destructive: false, redrawInMs: 600 });
    // A clock behind the worker's reads no time passed.
    expect(stopControl(9_000, 8_000).label).toBe("Stopping 0:00");
    expect(stopControl(1_000, 11_000)).toEqual({ phase: "force_stop", label: "Force stop", action: "force_stop", destructive: true });
  });
});
