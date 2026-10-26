// Claude does not retry a response the API cut off after output began, and
// gives up on persistent overload; the turn just ends on an API error. Such
// errors usually clear, so continue the turn after a pause, a few times.
// Muxscope hides these errors and shows the one after the last try; keep
// MAX_CONTINUATIONS equal to src/providers/claude.rs.
const TRANSIENT = new Set(['server_error', 'overloaded']);
export const MAX_CONTINUATIONS = 3;
const DELAYS = [5_000, 30_000, 120_000];
export const CONTINUE = 'Your previous response was cut off by a temporary API error. ' +
  'Continue where you left off, without repeating work you already finished.';

export class Continuation {
  constructor() {
    this.attempts = 0;
    this.error = null;
    this.timer = null;
    this.waiting = null;
  }

  // StopFailure names the kind of API error a turn ends on, before or after
  // the turn's completion is heard.
  failed(error) {
    this.error = error;
    const waiting = this.waiting;
    this.waiting = null;
    if (waiting) this.ended(waiting.api, 'error', waiting.ready);
  }

  // The user's own input continues the work; a pending try is not needed.
  reset() {
    this.cancel();
    this.attempts = 0;
    this.error = null;
    this.waiting = null;
  }

  cancel() {
    this.timer?.cancel();
    this.timer = null;
  }

  // ready() is checked when the pause ends: nothing else happened meanwhile.
  ended(api, reason, ready) {
    const error = this.error;
    this.error = null;
    this.waiting = null;
    this.cancel();
    if (reason === 'error' && error === null) {
      this.waiting = { api, ready };
      return;
    }
    if (reason !== 'error') {
      if (reason === 'answer') this.attempts = 0;
      return;
    }
    if (!TRANSIENT.has(error) || this.attempts >= MAX_CONTINUATIONS) {
      this.attempts = 0;
      return;
    }
    const delay = DELAYS[this.attempts++];
    this.timer = api.clock.after(delay, () => {
      this.timer = null;
      if (ready()) void api.prompt.submit({ text: CONTINUE }).catch(() => {});
    });
  }
}

// Muxscope's own continuation enters as a framed plugin prompt; the bridge
// submits the owner's prompts as their own words.
export const isContinuation = origin =>
  origin?.kind === 'plugin' && origin.name === 'muxscope' && origin.asUser !== true;
