import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { type Message, fromWire, parseAnswered } from "./models";
import { askedPages, isResolvedMenu, questionCard, questionCount, questionTitle, showsButtons } from "./question";
import type * as Wire from "./wire";
import { engineState } from "../test/messages";

function wire(fields: Partial<Wire.Message> & Pick<Wire.Message, "id" | "from">): Wire.Message {
  return { ts: 0, kind: "text", text: "", format: "plain", ...fields };
}

const cancel = { text: "Cancel", data: "q:c", role: "cancel" as const };

/** A page of a question menu as the server sends it, live or resolved. */
function pageWire(id: string, card: Partial<Wire.Question>, resolved = true): Wire.Message {
  const options = card.options ?? [];
  const actions = card.actions ?? [cancel];
  return wire({
    id,
    topic: "t1",
    from: "agent",
    ts: Number(id),
    format: "question",
    text: `Question ${card.step ?? ""}\n${card.prompt ?? ""}`,
    question: { review: false, prompt: "", multi: false, freeform: false, options, actions, extras: [], submits_on_pick: false, ...card, ...(resolved ? { resolved: true } : {}) },
    ...(resolved ? {} : { buttons: [...options.map((o) => [{ text: String(o.number), data: o.data }]), actions] }),
  });
}
const page = (id: string, card: Partial<Wire.Question>, resolved = true): Message => fromWire(pageWire(id, card, resolved));

const option = (number: number, label: string) => ({ number, label, recommended: false, selected: false, data: `q:p:${number}` });
const targetWire = (resolved = true) => pageWire("10", { step: 1, steps: 2, prompt: "Target\nWhere should the release go first?", options: [option(1, "Staging"), option(2, "Production")] }, resolved);
const regressionWire = (id = "11") => pageWire(id, { step: 2, steps: 2, prompt: "Regression\nWhen did it start?", options: [option(1, "Today")] });
const reviewWire = (id = "14") => pageWire(id, { review: true, prompt: "Question 1\nTarget\nWhere should the release go first?\nChoice: Staging" });
const promptWire = (id: string) => wire({ id, topic: "t1", from: "agent", ts: Number(id), text: "Reply to this message with your custom answer (up to 16 KiB).", reply_prompt: true });
const replyWire = (id: string, to: string, text: string) => wire({ id, topic: "t1", from: "owner", ts: Number(id), text, reply_to: to, outcome: "accepted" });
const receiptWire = (id: string, answered: Wire.Answered) => wire({ id, topic: "t1", from: "agent", ts: Number(id), text: answered.cancelled ? "Question cancelled." : "Question answered.\n…", answered });
const finalWire = (id: string) => wire({ id, topic: "t1", from: "agent", ts: Number(id), text: "Done.", format: "markdown" });
const target = (resolved = true) => fromWire(targetWire(resolved));
const regression = (id = "11") => fromWire(regressionWire(id));
const review = (id = "14") => fromWire(reviewWire(id));
const prompt = (id: string) => fromWire(promptWire(id));
const reply = (id: string, to: string, text: string) => fromWire(replyWire(id, to, text));
const receipt = (id: string, answered: Wire.Answered) => fromWire(receiptWire(id, answered));
const final = (id: string) => fromWire(finalWire(id));
/** The chat of these messages as the kit folds its questions. */
const grouped = (messages: Wire.Message[]): Message[] => chat.questions(engineState(messages), "t1", 1000);
const answer: Wire.Answered = {
  cancelled: false,
  items: [
    { header: "Target", question: "Where should the release go first?", choices: ["Staging"] },
    { header: "Regression", question: "When did it start?", custom: "Yesterday", note: "Only on Safari" },
  ],
};

describe("answers", () => {
  it("parses the answer the agent took, and drops what is malformed", () => {
    expect(parseAnswered(answer)).toEqual(answer);
    expect(parseAnswered({ cancelled: true, items: [{ question: "Why?", choices: [] }] })).toEqual({ cancelled: true, items: [{ question: "Why?" }] });
    // Blank fields and choices go; an item without its question goes.
    expect(parseAnswered({ cancelled: false, items: [{ header: " ", question: "Pick", choices: ["A", "", 3], custom: "  ", note: "n" }, { choices: ["B"] }] })).toEqual({
      cancelled: false,
      items: [{ question: "Pick", choices: ["A"], note: "n" }],
    });
    // A cancellation may stand alone; an answer to nothing is none.
    expect(parseAnswered({ cancelled: true, items: [] })).toEqual({ cancelled: true, items: [] });
    expect(parseAnswered({ cancelled: false, items: [] })).toBeUndefined();
    expect(parseAnswered({ items: [] })).toBeUndefined();
    expect(parseAnswered("Question answered.")).toBeUndefined();
    expect(receipt("20", answer).answered).toEqual(answer);
    expect(fromWire(wire({ id: "21", from: "agent", text: "plain" })).answered).toBeUndefined();
  });
});

describe("buttons", () => {
  it("show for questions in a shared chat while the sharer answers, never for its approvals", () => {
    const question = target(false);
    const approval = fromWire(wire({ id: "30", topic: "t1", from: "agent", text: "Approval needed", approval: { tool: "Bash", title: "Push" }, buttons: [[{ text: "Allow once", data: "a:1" }, { text: "Deny", data: "a:2", role: "cancel" }]] }));
    const linked: Wire.SharedFrom = { by: "Ana", state: "linked" };
    expect(showsButtons(question, undefined)).toBe(true);
    expect(showsButtons(approval, undefined)).toBe(true);
    expect(showsButtons(question, linked)).toBe(true);
    expect(showsButtons(approval, linked)).toBe(false);
    expect(showsButtons(question, { ...linked, state: "unreachable" })).toBe(false);
    expect(showsButtons({ ...question, question: { ...question.question!, answerable: { by: "message" } } }, undefined)).toBe(false);
  });
});

describe("resolved question menus", () => {
  it("are menus without buttons, and a cleared menu turns resolved at once", () => {
    const live = target(false);
    expect(isResolvedMenu(live)).toBe(false);
    expect(questionCard(live)).toBeDefined();
    expect(isResolvedMenu(target())).toBe(true);
    expect(questionCard(target())).toBeUndefined();
    expect(isResolvedMenu(final("30"))).toBe(false);

    let state = chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features: {}, groups: [], topics: [{ id: "t1", title: "a", state: "question", master: false, manager: false, read: "0", created_ms: 0 }], messages: [], root_read: "0", queues: [] })[0];
    state = chat.apply(state, { type: "message", seq: 2, message: wire({ id: "10", topic: "t1", from: "agent", format: "question", text: "Q", question: { review: false, prompt: "Q", multi: false, freeform: false, options: [], actions: [cancel], extras: [], submits_on_pick: false }, buttons: [[cancel]] }) })[0];
    expect(isResolvedMenu(chat.find(state, "t1", "10")!)).toBe(false);
    state = chat.apply(state, { type: "buttons_cleared", seq: 3, topic: "t1", id: "10" })[0];
    const cleared = chat.find(state, "t1", "10")!;
    expect(cleared.buttons).toEqual([]);
    expect(cleared.question?.resolved).toBe(true);
    expect(isResolvedMenu(cleared)).toBe(true);
  });

  it("read as one: the pages, the reply prompts, and the owner's replies, with how the question ended", () => {
    const messages = grouped([finalWire("5"), targetWire(), regressionWire(), promptWire("12"), replyWire("13", "12", "Yesterday"), reviewWire(), receiptWire("15", answer), finalWire("16")]);
    // The receipt right after stands for the menus, as iOS's AnsweredCard does.
    expect(messages.map((m) => m.id)).toEqual(["5", "15", "16"]);
    const unit = messages[1];
    expect(unit.answered).toEqual(answer);
    expect(unit.questionRun?.map((m) => m.id)).toEqual(["10", "11", "12", "13", "14"]);
    expect(unit.resolution).toBe("answered");
    expect(unit.ts).toBe(15);
    expect(unit.text).toBe(receipt("15", answer).text);
    // Without a receipt right after, the menus show as their first, which opens to every page.
    const line = grouped([targetWire(), regressionWire(), finalWire("16")])[0];
    expect(line.id).toBe("10");
    expect(line.ts).toBe(10);
    expect(line.buttons).toEqual([]);
    expect(line.text).toContain("Where should the release go first?");
    expect(line.questionRun?.map((m) => m.text).join("\n")).toContain("When did it start?");
    expect(questionTitle(unit.questionRun!)).toBe("Target");
    expect(questionCount(unit.questionRun!)).toBe(2);
    // Nothing to group leaves the list as it was.
    expect(grouped([finalWire("1"), targetWire(false)]).map((m) => [m.id, m.questionRun])).toEqual([["1", undefined], ["10", undefined]]);
  });

  it("say cancelled, or resolved when no answer followed before another question", () => {
    const cancelled = grouped([targetWire(), regressionWire(), receiptWire("15", { ...answer, cancelled: true, items: answer.items.map(({ header, question }) => ({ header, question })) })]);
    expect(cancelled.map((m) => m.id)).toEqual(["15"]);
    expect(cancelled[0].resolution).toBe("cancelled");
    // A receipt right after the menus stands for them, as on iOS, whatever it names.
    const elsewhere = receiptWire("15", { cancelled: false, items: [{ question: "Which port?", choices: ["80"] }] });
    expect(grouped([targetWire(), elsewhere]).map((m) => [m.id, m.questionRun?.length, m.resolution])).toEqual([["15", 1, "answered"]]);
    // Answered in the terminal: no receipt, the agent just went on.
    expect(grouped([targetWire(), finalWire("16")])[0].resolution).toBe("resolved");
    expect(grouped([targetWire()])[0].resolution).toBe("resolved");
    // A newer question means this one ended without an answer from here.
    expect(grouped([targetWire(), pageWire("20", { step: 1, steps: 1, prompt: "Another?" }, false), receiptWire("21", answer)])[0].resolution).toBe("resolved");
    // A question that went on without an answer is not answered by the next one's receipt.
    const other = pageWire("7", { step: 1, steps: 1, prompt: "Which port?" });
    expect(grouped([other, finalWire("8"), targetWire(), receiptWire("15", answer)]).map((m) => [m.id, m.resolution])).toEqual([
      ["7", "resolved"],
      ["8", undefined],
      ["15", "answered"],
    ]);
    expect(grouped([reviewWire(), receiptWire("15", answer)])[0].resolution).toBe("answered");
  });

  it("leave the prompts after the last page in the chat, the answer after them ending the question", () => {
    const answered = grouped([targetWire(), promptWire("12"), replyWire("13", "12", "Yesterday"), receiptWire("15", answer)]);
    expect(answered.map((m) => [m.id, m.resolution])).toEqual([
      ["10", "answered"],
      ["12", undefined],
      ["13", undefined],
      ["15", undefined],
    ]);
    expect(answered[0].questionRun?.map((m) => m.id)).toEqual(["10"]);
    // Resolved in the terminal while waiting for the typed answer: the prompt stays its own.
    expect(grouped([targetWire(), promptWire("12"), finalWire("16")]).map((m) => m.id)).toEqual(["10", "12", "16"]);
    // Anything else ends the run: an owner message that answers no prompt, or a live menu.
    expect(grouped([targetWire(), replyWire("13", "99", "unrelated"), regressionWire("15")]).map((m) => m.id)).toEqual(["10", "13", "15"]);
    expect(grouped([targetWire(), pageWire("12", { step: 2, steps: 2, prompt: "Live" }, false)]).map((m) => m.id)).toEqual(["10", "12"]);
  });

  it("open to each question as last asked, with what the owner typed there", () => {
    const again = page("18", { step: 1, steps: 2, prompt: "Target\nWhere should the release go first?", options: [option(1, "Staging")], extras: ["Note: soak it"] });
    const run = [target(), regression(), prompt("12"), reply("13", "12", "Yesterday"), again, review()];
    const pages = askedPages(run);
    expect(pages.map((p) => p.page.step)).toEqual([1, 2]);
    expect(pages[0].page.extras).toEqual(["Note: soak it"]);
    expect(pages[1].replies.map((r) => r.text)).toEqual(["Yesterday"]);
    // The review page only when it is all there is.
    expect(askedPages([review()]).map((p) => p.page.review)).toEqual([true]);
    expect(questionTitle([review()])).toBe("Review answers");
    expect(questionCount([review()])).toBe(1);
  });
});
