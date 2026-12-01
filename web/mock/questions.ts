// Question menus, as the router draws and answers them.

import { type J, newId } from "./base";
import { emit, later, out, setState } from "./engine";
import { add, derive, drafts, messages } from "./world";

// MARK: Question menus, as the router draws and answers them

/** One question of an agent's question, as its provider asks it. */
interface AskItem {
  header?: string;
  question: string;
  options: { label: string; detail?: string }[];
  recommended?: number;
  multi?: boolean;
  /** Takes a typed answer: true unless said otherwise. */
  custom?: boolean;
}

/** An open question's answers so far, as the router keeps them. */
export interface Draft {
  topic: string;
  key: string;
  items: AskItem[];
  notes: boolean;
  /** What the agent says once it has the answer. */
  then: string;
  /** Bumped by every page change: older pages' buttons go stale. */
  gen: number;
  page: number;
  selections: { options: boolean[]; custom?: string; note?: string }[];
  /** Every menu shown for it; all lose their buttons once it is answered or cancelled. */
  menus: string[];
  /** One of Claude's own dialogs in its terminal: no Cancel, and a reply picks the option it names. */
  dialog: boolean;
  /** Other / custom or note pressed: a reply to that menu is it. */
  awaiting?: { kind: "custom" | "note"; menu: string };
  /** The owner's messages sent while it is open, waiting for it. */
  held: J[];
}

function token(d: Draft, action: string, option?: number): string {
  return `q:${d.key}:${d.gen}:${action}-${d.page}${option === undefined ? "" : `:${option}`}`;
}

function extrasText(s: Draft["selections"][number]): string {
  let text = "";
  if (s.custom !== undefined) text += `\nCustom answer: ${s.custom}\n`;
  if (s.note !== undefined) text += `${s.custom !== undefined || s.options.some(Boolean) ? "\nNote: " : "\nNote (not sent without a choice or custom answer): "}${s.note}\n`;
  return text;
}

/** Every question with its answer so far, as the review page and the receipt list them. */
function answersText(d: Draft): string {
  return d.items
    .map((item, i) => {
      const s = d.selections[i];
      let text = `\nQuestion ${i + 1}\n${item.header ? `${item.header}\n` : ""}${item.question}\n`;
      item.options.forEach((o, j) => s.options[j] && (text += `Choice: ${o.label}\n`));
      if (!s.options.some(Boolean) && s.custom === undefined) text += "No choices selected.\n";
      return text + extrasText(s);
    })
    .join("");
}

/** The current page as the router shows it: its text, native card, and buttons. */
function menuOf(d: Draft): J {
  const cancel = { text: "Cancel", data: token(d, "cancel"), role: "cancel" };
  const cancels = d.dialog ? [] : [cancel];
  if (d.page === d.items.length) {
    const back = { text: "Back", data: token(d, "back") };
    const submit = { text: "Submit", data: token(d, "submit") };
    return {
      text: "Review answers\n" + answersText(d),
      question: { review: true, prompt: answersText(d).trim(), multi: false, freeform: false, options: [], actions: [back, submit, cancel], extras: [], submits_on_pick: false },
      buttons: [[back, submit], [cancel]],
    };
  }
  const item = d.items[d.page];
  const s = d.selections[d.page];
  const prompt = `${item.header ? `${item.header}\n` : ""}${item.question}`;
  let text = `Question ${d.page + 1} of ${d.items.length}\n${prompt}`;
  text += item.multi ? "\n\nChoose any options, then Done (none is allowed).\n" : item.options.length ? "\n\nChoose one option.\n" : "\n\nUse Other / custom to reply with your answer.\n";
  item.options.forEach((o, i) => (text += `\n${i + 1}. ${o.label}${item.recommended === i ? " (recommended)" : ""}${s.options[i] ? " (selected)" : ""}\n${o.detail ? `${o.detail}\n` : ""}`));
  const extras = extrasText(s);
  text += extras;
  const actions: J[] = [];
  if (item.custom !== false) actions.push({ text: "Other / custom", data: token(d, "custom"), role: "reply" });
  if (d.notes) actions.push({ text: "Add / edit note", data: token(d, "note"), role: "reply" });
  if (item.multi) actions.push({ text: "Done", data: token(d, "done") });
  if (d.page > 0) actions.push({ text: "Back", data: token(d, "back") });
  const options = item.options.map((o, i) => ({ number: i + 1, label: o.label, ...(o.detail ? { detail: o.detail } : {}), recommended: item.recommended === i, selected: s.options[i], data: token(d, "pick", i) }));
  return {
    text,
    question: {
      step: d.page + 1,
      steps: d.items.length,
      review: false,
      prompt: prompt.trim(),
      multi: !!item.multi,
      freeform: !item.options.length,
      options,
      actions: [...actions, ...cancels],
      extras: extras.split("\n").filter(Boolean),
      submits_on_pick: !item.multi && d.items.length === 1,
    },
    buttons: [...options.map((o) => [{ text: String(o.number), data: o.data }]), ...(actions.length ? [actions] : []), ...(cancels.length ? [cancels] : [])],
  };
}

/** Shows the question's current page as a new menu; earlier ones keep their buttons until it is answered. */
function showMenu(d: Draft, ts = Date.now(), live = true): J {
  const menu = derive({ id: newId(), topic: d.topic, from: "agent", ts, kind: "text", format: "question", ...menuOf(d) });
  messages.push(menu);
  d.menus.push(menu.id);
  if (live) emit({ type: "message", message: menu });
  return menu;
}

/** An agent asks a question: its first page shows as a menu. */
export function ask(topic: string, key: string, items: AskItem[], options: { then: string; notes?: boolean; dialog?: boolean; ts?: number; live?: boolean }): J {
  const d: Draft = { topic, key, items, notes: options.notes ?? false, then: options.then, gen: 0, page: 0, selections: items.map((item) => ({ options: item.options.map(() => false) })), menus: [], dialog: options.dialog ?? false, held: [] };
  drafts[topic] = d;
  return showMenu(d, options.ts, options.live);
}

/** Questions a test can have an agent ask (GET /ask): two at once, a release and when it broke. */
export const askable: Record<string, { items: AskItem[]; then: string; notes?: boolean; dialog?: boolean }> = {
  release: {
    items: [
      { header: "Target", question: "Where should the release go first?", options: [{ label: "Staging", detail: "Soak for a day" }, { label: "Production" }, { label: "Both at once" }], recommended: 0 },
      { header: "Regression", question: "When did the checkout regression start?", options: [{ label: "Today" }, { label: "Last week" }] },
    ],
    notes: true,
    then: "Thanks. Staging first, and I'll bisect from yesterday.",
  },
  // Claude's own confirmation in its terminal, as the app transport sends it.
  mods: {
    items: [
      {
        header: "Mods",
        question: "Turn on the mods Claude writes in this session?",
        options: [{ label: "How does this work?" }, { label: "Turn them on" }, { label: "Not now", detail: "New and changed mods load without asking the next time this session starts." }],
        custom: false,
      },
    ],
    dialog: true,
    then: "Carrying on.",
  },
  // An MCP server's one-field form in Claude's terminal.
  form: {
    items: [{ header: "linear", question: "Which team should the issue go to?", options: [] }],
    dialog: true,
    then: "Filed it.",
  },
};

/** A press on a question menu, as the router takes it: only the current page's buttons count. */
export function pressQuestion(ws: any, message: J, data: string) {
  const toast = (text: string) => out(ws, JSON.stringify({ type: "toast", text }));
  // As the router says a press that did nothing.
  const refused = (text: string) => out(ws, JSON.stringify({ type: "toast", text, warning: true }));
  const d = drafts[message.topic];
  if (!d || !d.menus.includes(message.id)) return refused("That choice is no longer available");
  const move = (page: number) => {
    d.page = page;
    d.gen += 1;
    d.awaiting = undefined;
    toast("Question updated.");
    showMenu(d);
  };
  const advance = () => (d.items.length === 1 ? finishQuestion(d, false, toast) : move(d.page + 1));
  if (data === token(d, "cancel")) return finishQuestion(d, true, toast);
  if (d.page > 0 && data === token(d, "back")) return move(d.page - 1);
  const stale = () => {
    refused("Question view changed. Use the latest question buttons.");
    showMenu(d);
  };
  if (d.page === d.items.length) return data === token(d, "submit") ? finishQuestion(d, false, toast) : stale();
  const item = d.items[d.page];
  const s = d.selections[d.page];
  const picked = item.options.findIndex((_, i) => data === token(d, "pick", i));
  if (picked >= 0) {
    d.awaiting = undefined;
    if (item.multi) {
      s.options[picked] = !s.options[picked];
      return toast(`Option ${picked + 1} ${s.options[picked] ? "selected" : "removed"}`);
    }
    s.options.fill(false);
    s.options[picked] = true;
    s.custom = undefined;
    return advance();
  }
  if (item.multi && data === token(d, "done")) return advance();
  const typed = item.custom !== false && data === token(d, "custom") ? "custom" : d.notes && data === token(d, "note") ? "note" : undefined;
  if (!typed) return stale();
  // The app's composer replies to the card: no prompt message.
  d.awaiting = { kind: typed, menu: message.id };
  toast("Type your answer below.");
}

/**
 * What a reply to a question menu is: the pressed custom answer or note, or else the current
 * page's custom answer; to a dialog with options, the option it names.
 */
export function replyKind(d: Draft, replyTo: string | undefined): "custom" | "note" | "pick" | undefined {
  if (!replyTo || !d.menus.includes(replyTo) || d.menus[d.menus.length - 1] !== replyTo) return undefined;
  if (d.awaiting?.menu === replyTo) return d.awaiting.kind;
  if (d.dialog && d.items[d.page].options.length) return "pick";
  return d.page < d.items.length && d.items[d.page].custom !== false ? "custom" : undefined;
}

/** A message sent while the question is open: it waits, and goes once the question ends. */
export function holdBehind(d: Draft, owner: J) {
  d.held.push(owner);
  later(() => emit({ type: "edit", message: Object.assign(owner, derive({ ...owner, receipt: "waiting", cancellable: true })) }), 300);
}

/**
 * A typed custom answer or note: a custom answer to a single choice moves on, a note shows the
 * page again; a dialog's pick by number or label answers it, and one naming none shows it again.
 */
export function typedAnswer(d: Draft, text: string, kind: "custom" | "note" | "pick") {
  const s = d.selections[d.page];
  const item = d.items[d.page];
  d.awaiting = undefined;
  later(() => {
    if (drafts[d.topic] !== d) return;
    if (kind === "pick") {
      const named = text.trim().toLowerCase();
      const picked = item.options.findIndex((o, i) => named === String(i + 1) || named === o.label.toLowerCase());
      if (picked >= 0) {
        s.options.fill(false);
        s.options[picked] = true;
        return finishQuestion(d, false);
      }
    } else if (kind === "custom") {
      s.custom = text;
      if (!item.multi) {
        s.options.fill(false);
        if (d.items.length === 1) return finishQuestion(d, false);
        d.page += 1;
      }
    } else s.note = text;
    d.gen += 1;
    showMenu(d);
  }, 500);
}

/**
 * Answers or cancels the question: every menu it showed loses its buttons and
 * stays a resolved card, and a receipt says what the agent took.
 */
function finishQuestion(d: Draft, cancelled: boolean, toast?: (text: string) => void) {
  delete drafts[d.topic];
  for (const id of d.menus) {
    const menu = messages.find((m) => m.id === id);
    if (!menu?.buttons?.length) continue;
    delete menu.buttons;
    menu.question = { ...menu.question, resolved: true };
    emit({ type: "buttons_cleared", topic: d.topic, id });
  }
  toast?.(cancelled ? "Question cancelled." : "Answer submitted.");
  const answered = {
    cancelled,
    items: d.items.map((item, i) => {
      const s = d.selections[i];
      const choices = cancelled ? [] : item.options.filter((_, j) => s.options[j]).map((o) => o.label);
      return {
        ...(item.header ? { header: item.header } : {}),
        question: item.question,
        ...(choices.length ? { choices } : {}),
        ...(!cancelled && s.custom !== undefined ? { custom: s.custom } : {}),
        ...(!cancelled && s.note !== undefined ? { note: s.note } : {}),
      };
    }),
  };
  const text = cancelled ? "Question cancelled." : "Question answered.\n" + answersText(d);
  emit({ type: "message", message: add({ topic: d.topic, from: "agent", ts: Date.now(), format: "plain", text, answered }) });
  setState(d.topic, "running");
  // What waited for the question goes now, read with the turn.
  for (const owner of d.held) {
    later(() => {
      emit({ type: "outcome", topic: d.topic, id: owner.id, outcome: "accepted" });
      delete owner.cancellable;
      emit({ type: "edit", message: Object.assign(owner, derive({ ...owner, receipt: "read" })) });
    }, 600);
  }
  later(() => {
    emit({ type: "message", message: add({ topic: d.topic, from: "agent", ts: Date.now(), text: cancelled ? "Understood, I'll leave it as it is." : d.then }) });
    setState(d.topic, "idle");
  }, 1500);
}
