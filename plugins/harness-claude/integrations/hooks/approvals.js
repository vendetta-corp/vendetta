// What the owner approved from Vendetta in one loop, the main conversation's or
// a subagent's: each call waits to be made again there, and runs once.

// How long an approved call waits to be made again, from the end of Claude's
// first response that knows of it: the calls beside it have ended by then.
const APPROVAL_MS = 120000;
// The longest it waits in all, from the owner's answer.
const APPROVAL_BOUND_MS = 3600000;
// What a response that Claude ended itself stopped for: not one refused or out
// of room.
const ANSWERED = new Set(['tool_use', 'end_turn', 'stop_sequence']);

export class Approved {
  constructor() { this.clear(); this.steps = 0; }
  // `answeredAt` is when Claude's newest response, while any call waits, was
  // in whole: null while it streams. `left` is `turnEnded`'s.
  clear() {
    this.calls = [];
    this.answeredAt = null;
    this.left = null;
  }
  add(session, tool, input, now) {
    this.calls.push({ session, tool, input, told: false, until: null, bound: now + APPROVAL_BOUND_MS });
  }
  // A call the owner approved, made again unchanged and soon, is allowed
  // once, where Claude would have asked; never past a deny. It was made when
  // its response came, however long the calls before it then ran.
  take(session, tool, input, now) {
    const made = Math.min(now, this.answeredAt ?? now);
    const at = this.calls.findIndex(call => call.session === session && call.tool === tool &&
      call.input === input && now <= call.bound && (call.until === null || made <= call.until));
    if (at < 0) return false;
    this.calls.splice(at, 1);
    return true;
  }
  // The loop's next request goes out: every call of the step before has
  // ended, so its answer is the first Claude gives knowing what was approved.
  // True while an approval waits, whose response is to be watched.
  stepStarted() {
    this.steps++;
    this.answeredAt = null;
    for (const call of this.calls) call.told = true;
    return this.calls.length > 0;
  }
  // Its response is in whole: the two minutes of the approvals it is the first
  // to know of start, and only expired ones are dropped. One cut off (null) or
  // refused starts nothing.
  async stepAnswered(api, stopReason) {
    if (!this.calls.length || !ANSWERED.has(stopReason)) return;
    const step = this.steps;
    let now;
    // Unread, they keep waiting, within their bound.
    try { now = Math.floor(await api.clock.now()); } catch { return; }
    if (step !== this.steps) return;
    this.answeredAt = now;
    this.calls = this.calls.filter(call => now <= Math.min(call.bound, call.until ?? now));
    for (const call of this.calls) if (call.told) call.until ??= now + APPROVAL_MS;
  }
  // What the owner approved is for its turn, and for the one Vendetta itself
  // continues it with after an API error (Continuation), with no other prompt,
  // command or turn between. `left` tells that wait: 'error' until Vendetta
  // sends that prompt, 'continued' until its row joins, 'entered' until its
  // turn starts. Claude alone names a row's origin, so no message passes for
  // it, whatever it says. A subagent's turn is never continued so.
  turnEnded(reason) {
    if (reason !== 'error') this.calls = [];
    this.left = this.calls.length ? 'error' : null;
  }
  continued() {
    if (this.left === 'error') this.left = 'continued';
  }
  row(continuation) {
    if (continuation && this.left === 'continued') this.left = 'entered';
    else this.leftOver();
  }
  turnStarted(continuation) {
    if (this.left !== 'entered' || !continuation) this.calls = [];
    this.left = null;
  }
  // Nothing continues the turn they were left by, or something else came. What
  // the Mod itself submits never reaches its prompt.submit hook: each says so.
  leftOver() {
    if (this.left === null) return;
    this.calls = [];
    this.left = null;
  }
}
