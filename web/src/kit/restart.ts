// Restart, which resumes a chat's agent on the harness build a launch starts now: the shared kit's `restart` words.
import * as kit from "./rust";

/** "Claude 2.1.330 · update available": what a chat whose agent runs an older build shows. */
export function updateLabel(provider: string, running?: string): string {
  return kit.updateLabel(provider, running ?? "");
}

/** Whether a refused restart's message asks to offer restarting anyway (`busy:`). */
export function restartOffersForce(message: string): boolean {
  return kit.restartOffersForce(message);
}

/** What a Restart refused as busy asks before forcing. */
export function forceRestartPrompt(): string {
  return kit.forceRestartPrompt();
}

/** The title of that question, or of a switch's to headless or a terminal. */
export function restartQuestion(name: string, headless?: boolean): string {
  return kit.restartQuestion(name, headless);
}

/** What a switch to headless or a terminal refused as busy asks before forcing. */
export function forceSwitchPrompt(headless: boolean): string {
  return kit.forceSwitchPrompt(headless);
}
