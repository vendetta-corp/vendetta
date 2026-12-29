// The reply while Claude writes it, for whoever has its chat open. The text stays in memory here and
// goes to the helper alone. Nothing in the reply's own way waits: its hook only notes pieces, and a
// timer sends what gathered.

const GATHER_MS = 100;
// After a send the helper's pipe did not take.
const AGAIN_MS = 1000;
// The text of one line, under the helper's limit however JSON writes it.
const LINE_TEXT = 32768;

// More of a block than anyone reads as it comes: its row brings the rest.
const BLOCK_TEXT = 256 * 1024;

const highHalf = code => code >= 0xd800 && code < 0xdc00;

export class LiveReply {
  /** Someone reads along: said by the helper, over again with it. */
  watched = false;
  /** Whether the pieces of the response that goes on are read. */
  reading = false;
  /** The block being written, until its row is known or it is lost. */
  open = null;
  /** The blocks of the newest response that became rows: a Stop hook may send them back. */
  stored = [];
  /** What the helper is still to be told of: `{ n, text, sent, source, gone, over }`. */
  untold = new Set();
  last = 0;
  waiting = false;
  /** `send(pieces)` gives them to the helper; `after(ms, run)` runs later. */
  watch(on, send, after) {
    if (on) Object.assign(this, { send, after });
    if (on === this.watched) return;
    this.watched = on;
    // A new reader starts from what is still being written.
    this.untold = new Set(this.open ? [this.open] : []);
    if (this.open) this.open.sent = 0;
    this.stored = [];
    this.arm();
  }
  /** A response of the loop's starts. Whether its pieces are to be read: one nobody watches as it
   * starts passes by unread to its end, as reading costs. */
  begins(e) {
    if (e.agentId !== undefined) return false;
    this.lost();
    this.stored = [];
    this.reading = this.watched;
    return this.reading;
  }
  /** Another conversation begins: nothing of the one before is told on, nor what its response still
   * says. */
  clear() {
    this.reading = false;
    this.open = null;
    this.stored = [];
    this.untold = new Set();
  }
  /** One piece of it. After a block's text comes its end, and with that its row (`row`). A request
   * cut off and made again goes on in the same stream, from the first block, with no row for the
   * text before: anything more ahead of the row means that text is gone. */
  piece({ kind, text }) {
    if (!this.reading) return;
    if (kind === 'text') {
      if (this.open?.over) this.lost();
      if (!this.open) this.open = { n: ++this.last, text: '', sent: 0, source: null, gone: false, over: false };
      if (this.open.text.length >= BLOCK_TEXT) return;
      this.open.text = (this.open.text + text).slice(0, BLOCK_TEXT);
      this.changed(this.open);
    } else if (this.open?.over) this.lost();
    else if (this.open) this.open.over = true;
  }
  /** Claude stores a row of the model's: the open block is it from now on. After Escape too, with
   * what was written so far. */
  row(e) {
    if (!this.open || e.agentId !== undefined || !e.message.content.some?.(block => block.type === 'text')) return;
    this.open.source = e.uuid;
    this.stored.push(this.open);
    this.changed(this.open);
    this.open = null;
  }
  /** The open block became no row. */
  lost() {
    if (!this.open) return;
    this.takeBack([this.open]);
    this.open = null;
  }
  /** The newest response goes back to the model: its rows are no reply. */
  sentBack() {
    this.takeBack(this.stored);
    this.stored = [];
  }
  takeBack(blocks) {
    for (const block of blocks) {
      block.gone = true;
      this.changed(block);
    }
  }
  changed(block) {
    if (!this.watched) return;
    this.untold.add(block);
    this.arm();
  }
  arm(ms = GATHER_MS) {
    if (this.waiting || !this.watched || !this.untold.size) return;
    this.waiting = true;
    try { this.after(ms, () => void this.flush()); } catch { this.waiting = false; /* The next piece tries again. */ }
  }
  /** Tells what is new, one line at a time. One not taken is told whole again, in its order: the
   * helper takes no block after a newer one. */
  async flush() {
    const { untold } = this;
    const pieces = [];
    const told = [];
    let left = LINE_TEXT;
    for (const block of this.watched ? untold : []) {
      if (left <= 0) break;
      const from = block.sent;
      let to = block.gone ? from : Math.min(block.text.length, from + left);
      // Half a character is no text: its other half comes with the next piece, or never.
      const half = to > from && highHalf(block.text.charCodeAt(to - 1));
      const all = block.gone || to === block.text.length;
      if (half) to--;
      if (to === from && !all) break;
      if (all) untold.delete(block);
      if (to === from && !block.gone && !block.source) continue;
      left -= to - from;
      pieces.push({ block: block.n, ...(from === 0 ? { whole: true } : {}), text: block.text.slice(from, to),
        ...(block.gone ? { gone: true } : all && block.source ? { source: block.source } : {}) });
      told.push(block);
      block.sent = to;
    }
    let taken = true;
    try { if (pieces.length) await this.send(pieces); }
    catch {
      taken = false;
      for (const block of told) block.sent = 0;
      // Another reader's, or another conversation's, by now.
      if (this.untold === untold) this.untold = new Set([...told, ...untold]);
    }
    this.waiting = false;
    this.arm(taken ? GATHER_MS : AGAIN_MS);
  }
}
