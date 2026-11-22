// Opening the microphone and its audio tap, and what to tell the owner when either fails.

/** Why the microphone did not open, said as the owner can act on it. */
export class MicProblem extends Error {}

const CONSTRAINTS = { echoCancellation: true, noiseSuppression: true, autoGainControl: true };

/** What a failed `getUserMedia` means for the owner. */
export function micProblem(error: unknown): string {
  const name = error instanceof Error || (typeof DOMException !== "undefined" && error instanceof DOMException) ? (error as Error).name : "";
  switch (name) {
    case "NotAllowedError":
    case "PermissionDeniedError":
    case "SecurityError":
      return "Microphone blocked: allow it in the site settings.";
    case "NotFoundError":
    case "DevicesNotFoundError":
    case "OverconstrainedError":
      return "No microphone found.";
    case "NotReadableError":
    case "TrackStartError":
    case "AbortError":
      return "The microphone didn't start: another app may hold it.";
    default:
      return `The microphone didn't start${name ? ` (${name})` : ""}.`;
  }
}

/** The microphone, echo-cancelled where the browser can; throws a `MicProblem`. */
export async function openMicrophone(): Promise<MediaStream> {
  if (typeof navigator === "undefined" || !navigator.mediaDevices?.getUserMedia) throw new MicProblem("The microphone needs the page over https.");
  try {
    return await navigator.mediaDevices.getUserMedia({ audio: CONSTRAINTS });
  } catch (error) {
    // A device that takes none of the processing still records.
    if ((error as Error)?.name === "OverconstrainedError") {
      try {
        return await navigator.mediaDevices.getUserMedia({ audio: true });
      } catch (again) {
        throw new MicProblem(micProblem(again));
      }
    }
    throw new MicProblem(micProblem(error));
  }
}

/** Loads the tap (`vendetta-tap`) into `context` from the page's own origin; throws a `MicProblem`. */
export async function addTap(context: AudioContext): Promise<void> {
  try {
    const url = (await import("./tap.worklet.js?url")).default;
    await context.audioWorklet.addModule(url);
  } catch {
    throw new MicProblem("The microphone's audio didn't load: reload the page.");
  }
}

/** The text of a failure: a `MicProblem`'s own, else `fallback`. */
export function problemText(error: unknown, fallback: string): string {
  return error instanceof MicProblem ? error.message : fallback;
}
