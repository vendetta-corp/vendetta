import { afterEach, describe, expect, it, vi } from "vitest";
import { MicProblem, micProblem, openMicrophone } from "./mic";

const named = (name: string) => Object.assign(new Error(name), { name });

describe("the microphone", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("says what each failure means for the owner", () => {
    expect(micProblem(named("NotAllowedError"))).toBe("Microphone blocked: allow it in the site settings.");
    expect(micProblem(named("NotFoundError"))).toBe("No microphone found.");
    expect(micProblem(named("NotReadableError"))).toBe("The microphone didn't start: another app may hold it.");
    expect(micProblem(named("TypeError"))).toBe("The microphone didn't start (TypeError).");
  });

  it("asks again without processing where the device takes none of it", async () => {
    const getUserMedia = vi.fn(async (constraints: MediaStreamConstraints) => {
      if (constraints.audio !== true) throw named("OverconstrainedError");
      return "stream" as unknown as MediaStream;
    });
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia } });
    await expect(openMicrophone()).resolves.toBe("stream");
    expect(getUserMedia).toHaveBeenCalledTimes(2);
  });

  it("fails with what to do, never silently", async () => {
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: async () => Promise.reject(named("NotAllowedError")) } });
    await expect(openMicrophone()).rejects.toEqual(new MicProblem("Microphone blocked: allow it in the site settings."));
    vi.stubGlobal("navigator", {});
    await expect(openMicrophone()).rejects.toEqual(new MicProblem("The microphone needs the page over https."));
  });
});
