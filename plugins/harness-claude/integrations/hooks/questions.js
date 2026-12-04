// Native schemas: Claude Code 2.1.296 generated claude-code-tools declarations.
const bytes = value => new TextEncoder().encode(JSON.stringify(value)).length;
const text = (value, max) => typeof value === 'string' && value.length > 0 && value.length <= max;
// Equal values regardless of object key order; Claude may reorder keys when drawing or returning input.
const canonical = value => Array.isArray(value) ? value.map(canonical)
  : value && typeof value === 'object' ? Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]))
  : value;
export const sameValue = (a, b) => JSON.stringify(canonical(a)) === JSON.stringify(canonical(b));
const questionKeys = new Set(['question', 'header', 'kind', 'description', 'options', 'multiSelect', 'placeholder', 'min', 'max', 'step', 'defaultValue', 'unit']);

export function describeQuestion(input, id) {
  const qs = input.questions;
  if (!Array.isArray(qs) || qs.length < 1 || qs.length > 4 || qs.some(q => !q || typeof q !== 'object') || new Set(qs.map(q => q.question)).size !== qs.length) return null;
  const questions = [];
  for (const [index, q] of qs.entries()) {
    if (!q || Object.keys(q).some(k => !questionKeys.has(k)) || !text(q.question, 16384) || !text(q.header, 1024)) return null;
    const kind = q.kind ?? 'choice';
    if (!['choice', 'text', 'number'].includes(kind) || typeof q.multiSelect !== 'boolean') return null;
    const options = q.options;
    if (!Array.isArray(options) || options.some(o => !o || typeof o !== 'object' || Object.keys(o).some(k => !['label', 'description', 'preview'].includes(k)))) return null;
    if (kind === 'choice' && (options.length < 2 || options.length > 4 || new Set(options.map(o => o.label)).size !== options.length)) return null;
    if (kind !== 'choice' && (options.length || q.multiSelect)) return null;
    // Claude only describes the header and label limits; multi-select answers join labels with ", ".
    if (options.some(o => !o || !text(o.label, 1024) || (q.multiSelect && o.label.includes(',')) || (o.description !== undefined && typeof o.description !== 'string') || (o.preview !== undefined && typeof o.preview !== 'string'))) return null;
    if (kind === 'number' && (!Number.isFinite(q.min) || !Number.isFinite(q.max) || q.min > q.max || (q.step !== undefined && (!Number.isFinite(q.step) || q.step <= 0)))) return null;
    let label = q.question;
    if (kind === 'number') label += ` (${q.min}–${q.max}${q.step === undefined ? '' : `; step ${q.step}`}${q.unit ? ` ${q.unit}` : ''})`;
    questions.push({ id: String(index), question: label, header: q.header, options: options.map(o => ({ ...o })), multi: q.multiSelect, custom: true });
  }
  const wire = { id, questions };
  return bytes(wire) <= 65536 ? wire : null;
}

// Returns only a documented AskUserQuestion result, never a permission decision.
// Annotation value shapes are undeclared. Cancellation uses native turn.abort in
// the bridge, not an invented AskUserQuestion result.
export function nativeAnswer(input, wire, command) {
  if (command.cancel || command.question_id !== wire.id || !Array.isArray(command.answers) || command.answers.length !== wire.questions.length) return null;
  const answers = { ...(input.answers ?? {}) };
  let annotations;
  const seen = new Set();
  for (const answer of command.answers) {
    if (!answer || typeof answer !== 'object') return null;
    const i = wire.questions.findIndex(q => q.id === answer.id);
    if (i < 0 || seen.has(i) || !Array.isArray(answer.selected_options) || new Set(answer.selected_options).size !== answer.selected_options.length) return null;
    seen.add(i);
    if (answer.note !== undefined && (typeof answer.note !== 'string' || new TextEncoder().encode(answer.note).length > 16384)) return null;
    if (answer.custom_input !== undefined && (typeof answer.custom_input !== 'string' || new TextEncoder().encode(answer.custom_input).length > 16384)) return null;
    const q = input.questions[i];
    const selected = answer.selected_options;
    const custom = answer.custom_input ?? '';
    if (selected.some(s => typeof s !== 'string' || !wire.questions[i].options.some(o => o.label === s))) return null;
    if ((selected.length && custom && !q.multiSelect) || (!selected.length && !custom) || (!q.multiSelect && selected.length > 1)) return null;
    if ((q.kind ?? 'choice') !== 'choice' && selected.length) return null;
    if (q.kind === 'number') {
      if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$/.test(custom)) return null;
      const n = Number(custom);
      if (!Number.isFinite(n) || n < q.min || n > q.max) return null;
      if (q.step !== undefined) {
        const steps = (n - q.min) / q.step;
        if (Math.abs(steps - Math.round(steps)) > 1e-9) return null;
      }
    }
    // A multi-select's own words follow its picks, joined as Claude joins labels.
    Object.defineProperty(answers, q.question, { value: [...selected, ...(custom ? [custom] : [])].join(', '), enumerable: true, configurable: true, writable: true });
    // A note is Claude's own per-question annotation, which the model reads.
    if (answer.note) {
      annotations ??= { ...(input.annotations ?? {}) };
      Object.defineProperty(annotations, q.question, { value: { ...(annotations[q.question] ?? {}), notes: answer.note }, enumerable: true, configurable: true, writable: true });
    }
  }
  annotations ??= input.annotations;
  return { questions: input.questions, answers, ...(annotations === undefined ? {} : { annotations }) };
}

export function sameNativeAnswer(result, expected) {
  return result && !result.deny && !result.isError && result.result &&
    sameValue(result.result.questions, expected.questions) &&
    sameValue(result.result.answers, expected.answers) &&
    sameValue(result.result.annotations, expected.annotations) &&
    !result.result.followUp && result.result.afkTimeoutMs === undefined;
}

// Claim synchronously, before resolving either branch: late remote messages lose.
export function questionRace() {
  let winner = null;
  let resolve;
  const remote = new Promise(r => { resolve = r; });
  return {
    remote,
    get winner() { return winner; },
    claim(kind, value) {
      if (winner !== null) return false;
      winner = kind;
      if (kind === 'remote') resolve(value);
      return true;
    },
  };
}
