// Which of Claude's rows each message Vendetta gave it is. Texts are compared here, in memory, and
// never sent on: the helper gets the messages' ids and the row's.

// As the Mod marks a message that joins a tool result (bridge.js), and as history finds it again
// there (`steered`, src/lib.rs).
const STEERED = 'The user sent a new message while you were working:\n';
// The line end it closes with tells it from one typed in the terminal, which has none.
export const steering = text => `${STEERED}${text}\n`;
const isSteered = block => {
  if (block?.type !== 'text' || typeof block.text !== 'string' || !block.text.startsWith(STEERED)) return false;
  const said = block.text.slice(STEERED.length);
  return said.trim() !== '' && (said.endsWith('\n') || !said.trim().startsWith('<'));
};
// Before text that starts with a slash and is no command.
export const PLAIN = '\u2060';
const said = text => text.trim().replace(PLAIN, '');
export const same = (a, b) => typeof a === 'string' && said(a) === said(b);

const MAX_GIVEN = 64;

export class Rows {
  /** What Claude was given and has not stored, in that order: `{ ids, text, from }`. */
  given = [];
  // `from` is where Claude says the row is from: this plugin, or its own prompt (`composer`).
  give(prompts, text, from = 'plugin') {
    const entry = { ids: prompts.map(({ id }) => id), text, from };
    this.given = [...this.given.slice(1 - MAX_GIVEN), entry];
    return entry;
  }
  // Claude refused it: no row is taken for it any more.
  forget(entry) { this.given = this.given.filter(other => other !== entry); }
  // The messages a stored row is. A rename's reminder and the owner's own typing match none.
  stored(e) {
    if (e.agentId !== undefined) return null;
    const { origin } = e;
    if (origin?.kind === 'plugin' && (origin.name !== 'vendetta' || origin.asUser !== true)) return null;
    const { content } = e.message;
    const texts = typeof content === 'string' ? [content] : content.map(block => block?.text);
    const entry = this.given.find(({ text, from }) => from === origin?.kind && texts.some(stored => same(stored, text)));
    if (entry) this.forget(entry);
    return entry?.ids ?? null;
  }
}

// The messages that the turn that runs, or ran last, began with or took since: by the ids Vendetta
// gave them under, null for one that came another way.
export class Turn {
  has = [];
  over = true;
  took(ids) {
    if (this.over) this.has = [];
    this.over = false;
    this.has.push(...ids);
  }
  // What wakes Claude by itself goes on with what it was told last.
  wakes() { this.over = false; }
  // One that began with no message told here.
  starts() { if (this.over) this.took([null]); }
  is(id) { return this.has.length === 1 && this.has[0] === id; }
}

// Which of a tool result's messages the last `count` are: others may have joined it before them.
export const joinedParts = (content, prompts) => {
  let part = content.filter(isSteered).length;
  return prompts.map(({ id }) => ({ id, part: part++ }));
};
