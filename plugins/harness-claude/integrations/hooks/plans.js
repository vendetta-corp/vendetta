// A plan the main loop made, open in its dialog, which the owner approves or
// rejects from Vendetta. Claude takes that answer from its PermissionRequest
// hook, held until the dialog closes: the terminal's own keeps working, and
// whoever answers first is the one it follows. In a session where the Mod
// handles no such event, a rejection ends the call and an approval is typed
// into the dialog (`held.typed`).

// How often the held hook looks for an answer, and in how many of those looks
// the plan's file is read: the terminal can edit it while the dialog is open.
export const PLAN_LOOK_MS = 250;
const LOOKS_PER_READ = 8;
// The longest plan told, in bytes as JSON: a longer one is the terminal's.
const MAX_PLAN_BYTES = 49152;
// The longest reason to reject one, in characters.
const MAX_WORDS = 4000;
const REJECTED = 'The owner rejected this plan from Vendetta. Stay in plan mode, change the plan, and ask for its approval again.';

// What Claude reads where the plan it took is not the one approved, and it can't plan on.
export const PLAN_CHANGED = 'The plan changed after the owner approved it from Vendetta, so it is not approved. Ask for its approval again.';

const encoder = new TextEncoder();

/** The plan an ask holds as Claude's dialog opens on it, `said` as the owner
 * reads it: null `shown` where only the terminal can show it whole. */
export function planOf(input, said) {
  const { plan, planFilePath: path } = input ?? {};
  return typeof path === 'string' && path ? { input, path, ...planText(plan, said) } : null;
}

function planText(text, said) {
  const shown = typeof text === 'string' && text.trim() ? said(text) : null;
  return { text, shown: shown !== null && encoder.encode(JSON.stringify(shown)).length <= MAX_PLAN_BYTES ? shown : null };
}

/** Whether a command can answer a plan: words come only with a rejection. */
export function answersPlan({ allow, words }) {
  return typeof allow === 'boolean' &&
    (words === undefined || (!allow && typeof words === 'string' && [...words].length <= MAX_WORDS));
}

/** Holds the dialog's hook until the owner answers from Vendetta or the dialog
 * closes, and gives the decision Claude takes; undefined leaves it as it was.
 * `held.open()` says the dialog still waits, `held.refuse(answer)` that an
 * answer did nothing, `held.changed()` that the plan is another one now, and
 * `held.given(answer)` that the decision goes to Claude. `held.typed(answer)`,
 * where there is one, takes an approval of the plan as shown, and the dialog
 * stays open for its key. Each wait is Claude's
 * own clock: a hook that waits on anything else is dropped after 40 s. */
export async function awaitPlan(api, ask, held, said) {
  for (let look = 1; ; look++) {
    await api.clock.after(PLAN_LOOK_MS, () => {});
    const answer = ask.answer;
    if (held.open() && (answer || look % LOOKS_PER_READ === 0)) {
      // Gone, it can't be known for the plan shown.
      let text = null;
      try { text = await api.fs.read(ask.plan.path); } catch { /* As changed. */ }
      if (held.open() && text !== ask.plan.text) {
        Object.assign(ask.plan, planText(text, said));
        // One given while the file was read is for the plan before too.
        const late = ask.answer;
        ask.answer = null;
        held.changed();
        if (late) await held.refuse(late);
        continue;
      }
    }
    if (!held.open()) {
      if (ask.answer) await held.refuse(ask.answer);
      return undefined;
    }
    if (!answer) continue;
    const { allow, words } = answer.command;
    if (allow && held.typed) {
      ask.answer = null;
      await held.typed(answer);
      continue;
    }
    answer.message = words?.trim() ? `The owner rejected this plan from Vendetta. What they want changed:\n\n${words.trim()}` : REJECTED;
    held.given(answer);
    if (!allow) return { behavior: 'deny', message: answer.message };
    // The commands it asks to run unasked are not on the card, so not approved.
    // Claude may still take the plan from its file: its call's end says so.
    const { allowedPrompts: _, ...input } = ask.plan.input;
    return { behavior: 'allow', updatedInput: { ...input, plan: ask.plan.text } };
  }
}

/** Whether the call ended as this answer says, not as the terminal's did. */
export function tookAnswer(answer, plan, result) {
  return answer.command.allow ? !result?.isError && result?.result?.plan === plan
    : (result?.isError === true && result.text === answer.message) || result?.deny === answer.message;
}
