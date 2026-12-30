// Replays fixtures/kit through the web's own functions, which call the shared
// Rust kit: the cases are what the iOS kit did, so both apps and the server agree.
import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { cardOf } from "./approval";
import { type SlashCommand, matchCommands, slashQuery, sourceBadge } from "./commands";
import { rendered } from "./markdown";
import * as kit from "./rust";
import { type Mention, type MentionRow, insertMention, mentionMenu, mentionRefs, queuedEdited, queuedShown, typingMention } from "./mentions";
import { markSummary, markTime, simplified, strokeBounds } from "./marks";
import { parseRuns } from "./schedules";
import { type Message, elapsedText, kindOf, originLabel, parseToolLine, rowMessages } from "./models";
import { isResolvedMenu } from "./question";
import type * as Wire from "./wire";
import { countdown } from "./timers";
import { addedHint, cueMark, lengthHint, normalized } from "./cues";
import { parseVtt, trackTitle } from "./vtt";
import { engineMessage, engineState } from "../test/messages";
import { inputBlocked } from "./sharing";

const files = import.meta.glob("../../../fixtures/kit/*.json", { eager: true, import: "default" });
const views = Object.values(import.meta.glob("../../../fixtures/list-order/views.json", { eager: true, import: "default" }))[0] as {
  shown: { name: string; groups: Record<string, string>; hidden: string[]; sections: { group: string; rows: string[] }[]; want: string[][] }[];
  matching: { name: string; rows: string[]; matched: string[]; want: string[] }[];
  covers: { name: string; master: string; sections: string[][]; chats: string[]; projects: number[]; want: string[]; everyone: string[]; all: string[] }[];
};
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fixture = (name: string): any => files[`../../../fixtures/kit/${name}.json`];

function close(actual: number[], expected: number[]) {
  expect(actual.length).toBe(expected.length);
  actual.forEach((value, i) => expect(value).toBeCloseTo(expected[i], 9));
}

describe("the shared kit's cases", () => {
  it("reads schedule runs and what triggered each", () => {
    const { history, runs } = fixture("schedules") as { history: unknown; runs: { occurrence: string; manual: boolean; trigger: string | null; replaced: string | null }[] };
    expect(parseRuns(history).map((r) => ({ occurrence: r.occurrence, manual: r.manual, trigger: r.trigger ?? null, replaced: r.replaced?.sessionId ?? null }))).toEqual(
      runs.map((r) => ({ occurrence: r.occurrence, manual: r.manual, trigger: r.trigger, replaced: r.replaced })),
    );
  });

  it("never previews a tool-call line", () => {
    const cases: { wire: Wire.Message; preview: string; running: string; idle: string }[] = fixture("tool_previews");
    expect(cases.length).toBeGreaterThan(0);
    for (const { wire, preview: shown, running, idle } of cases) {
      const state = engineState([wire]);
      expect(chat.preview(state, engineMessage(wire)), wire.id).toBe(shown);
      expect(chat.rowPreview(state, wire.topic, "running"), wire.id).toBe(running);
      expect(chat.rowPreview(state, wire.topic, "idle"), wire.id).toBe(idle);
    }
  });

  it("parses tool calls and names their kind", () => {
    const { kinds, lines } = fixture("tool_kinds") as { kinds: Record<string, string>; lines: { line: string; name: string | null; detail: string | null; described?: true }[] };
    for (const [name, kind] of Object.entries(kinds)) expect(kindOf(name), name).toBe(kind);
    for (const { line, name, detail, described } of lines) {
      const call = parseToolLine(line);
      expect(call?.name ?? null, line).toBe(name);
      expect(call?.detail ?? null, line).toBe(detail);
      expect(call?.described, line).toBe(described);
    }
  });

  it("folds approval cards' commands and edits", () => {
    const { cards } = fixture("approvals") as { cards: { approval: Wire.Approval; always?: Wire.AlwaysAllow; deny_words?: boolean; card: unknown }[] };
    expect(cards.length).toBeGreaterThan(0);
    for (const { approval, always, deny_words, card } of cards) expect(cardOf(approval, always, deny_words ?? false), approval.tool).toEqual(card);
  });

  it("splits Markdown into blocks", () => {
    for (const { text, blocks: expected } of fixture("markdown")) expect(rendered(text).blocks, JSON.stringify(text)).toEqual(expected);
  });

  it("finds what Foundation finds", () => {
    const { texts, queries } = fixture("search") as { texts: string[]; queries: { query: string; found: boolean[] }[] };
    for (const { query, found } of queries) {
      const q = chat.fold(query);
      texts.forEach((text, i) => expect(chat.fold(text).includes(q), `${query} in ${text}`).toBe(found[i]));
    }
  });

  it("types, inserts, and references mentions", () => {
    const cases = fixture("mentions");
    for (const { text, finished, term } of cases.typing) expect(typingMention(text, finished), text).toBe(term ?? undefined);
    const mention = (name: string, kind: Mention["kind"] = "agent", id = "x"): Mention => ({ kind, id, name });
    for (const { name, text, result } of cases.inserted) expect(insertMention(mention(name), text)).toBe(result);
    for (const { text, mentions, named } of cases.references) {
      const list = (mentions as { kind: Mention["kind"]; id: string; name: string }[]).map((m) => mention(m.name, m.kind, m.id));
      expect(mentionRefs(text, list)).toEqual(named);
    }
  });

  it("orders the @ menu, narrows it by project, and marks what was typed", () => {
    const { menu, marks } = fixture("mentions");
    for (const { name, change, chosen, rows, over, projects } of menu.cases) {
      const input = { ...menu.input, ...change };
      const said = (row: MentionRow) => {
        if ("count" in row) return `${row.kind} ${row.count}`;
        const item = { first: input.first, chat: input.chats, task: input.tasks }[row.kind][row.index];
        return `${row.kind} ${item.topic ?? item.title ?? item}`;
      };
      const got = mentionMenu(input);
      expect({ chosen: got.chosen, over: got.over, rows: got.rows.map(said) }, name).toEqual({ chosen, over, rows });
      if (projects) expect(got.projects.map((p) => p.id), name).toEqual(projects);
    }
    for (const { text, term, marks: want } of marks) expect([...kit.mentionMarks(text, term)], `${term} in ${text}`).toEqual(want);
  });

  it("shows an owner message without the references block, each name it lists a link", () => {
    for (const { text, shown } of fixture("mentions").shown) {
      const got = kit.mentionShown(text);
      expect(got === undefined || got === null ? null : JSON.parse(got), text).toEqual(shown);
      // The chat engine shows an owner's message so, and an agent's as it came.
      let state = chat.emptyState();
      for (const [index, from] of (["owner", "agent"] as const).entries()) {
        const message = { id: String(index + 1), topic: "t", from, ts: 1, kind: "text", format: "plain", text, rev: 0 };
        state = chat.apply(state, { type: "message", seq: index + 1, message })[0];
      }
      const [owner, agent] = state.messages["t"] ?? [];
      expect(owner.text).toBe(shown?.text ?? text);
      expect(owner.mentions ?? []).toEqual(shown?.mentions ?? []);
      expect([agent.text, agent.mentions]).toEqual([text, undefined]);
    }
  });

  it("shows a queued message without its block, and an edit keeps the references it still names", () => {
    for (const { queued, edited, text } of fixture("mentions").edited as { queued: string; edited: string; text: string }[]) {
      expect(queuedEdited(queued, edited), edited).toBe(text);
      expect(queuedShown(text)).toBe(edited);
    }
  });

  it("shows a team update with each member in a line, and Vendetta's prompts as Markdown", () => {
    for (const { text, shown } of fixture("team_updates") as { text: string; shown: string | null }[]) {
      expect(kit.teamShown(text) ?? null, text).toBe(shown);
      const message = { id: "1", topic: "t", from: "owner", ts: 1, kind: "text", format: "plain", text, rev: 0, origin: { kind: "worker", name: "Team update" } };
      const [owner] = chat.apply(chat.emptyState(), { type: "message", seq: 1, message })[0].messages["t"] ?? [];
      expect([owner.format, owner.text]).toEqual(["markdown", shown ?? text]);
    }
  });

  it("types and matches slash commands", () => {
    const cases = fixture("commands");
    for (const { text, name } of cases.typing) expect(slashQuery(text), text).toBe(name ?? undefined);
    const commands: SlashCommand[] = cases.commands.map((c: { name: string; description: string; source?: string }) => ({ name: c.name, description: c.description, source: c.source ?? "builtin" }));
    for (const { query, names, ranks } of cases.matching) {
      const found = matchCommands(commands, query);
      expect(found.map((m) => m.command.name), query).toEqual(names);
      expect(found.map((m) => m.rank), query).toEqual(ranks);
    }
    for (const { name, query, part } of cases.matched) {
      const span = matchCommands([{ name, description: "", source: "builtin" }], query)[0]?.span;
      expect(span ? name.slice(span[0], span[1]) : null, `${name} ${query}`).toBe(query ? part : null);
    }
    for (const { source, label } of cases.labels) expect(sourceBadge(source), source).toBe(label ?? undefined);
  });

  it("draws, times, and sums up marks", () => {
    const marks = fixture("marks");
    for (const s of marks.strokes) {
      const [x, y, w, h] = s.bounds;
      const bounds = strokeBounds({ width: s.width, points: s.points }, s.aspect);
      close([bounds.x, bounds.y, bounds.w, bounds.h], [x, y, w, h]);
      const simple = simplified({ width: s.width, points: s.points }, s.aspect);
      close([simple.width, ...simple.points.flat()], [s.simplified.width, ...s.simplified.points.flat()]);
    }
    for (const { ms, time } of marks.times) expect(markTime(ms)).toBe(time);
    for (const s of marks.summaries) {
      const time = s.at !== undefined ? { at: s.at } : s.segment ? { start: s.segment[0], end: s.segment[1] } : undefined;
      const region = s.region === "rect" ? { rect: { x: 0, y: 0, w: 0.1, h: 0.1 } } : s.region ? { stroke: { width: 0.03, points: [] } } : undefined;
      expect(markSummary({ time, region } as never)).toBe(s.summary);
    }
  });
  it("reads clocks, elapsed times, and origins", () => {
    const { clocks, messages } = fixture("models") as {
      clocks: { seconds: number; clock: string; elapsed: string }[];
      messages: { wire: { origin?: { kind: string; name?: string } }; message: { origin: { lead: string; label: string | null; kind: string; name: string | null } | null } | null }[];
    };
    for (const { seconds, clock, elapsed } of clocks) {
      expect(countdown(seconds), String(seconds)).toBe(clock);
      expect(elapsedText(seconds * 1000), String(seconds)).toBe(elapsed);
    }
    for (const { message } of messages) {
      const origin = message?.origin;
      if (!origin) continue;
      const label = originLabel({ kind: origin.kind as "agent", ...(origin.name !== null ? { name: origin.name } : {}) });
      expect(label).toEqual(origin.label !== null ? { lead: origin.lead, name: origin.label } : { lead: origin.lead });
    }
  });
  it("words shares and token counts", () => {
    const people = fixture("people");
    for (const { linked, composer } of people.shared) expect(inputBlocked({ by: "Georgi", state: linked ? "linked" : "unreachable" }) ?? null).toBe(composer);
    for (const { count, text } of people.tokens) expect(kit.wordsTokens(count)).toBe(text);
  });
  it("reads tracks, hints, and cue marks", () => {
    const subs = fixture("subtitles");
    for (const { text, cues } of subs.vtt) expect(parseVtt(text) ?? null, JSON.stringify(text)).toEqual(cues);
    for (const { text, normalized: n } of subs.normalized) expect(normalized(text)).toBe(n);
    const close = (got: { estimate: number; text: string; long: boolean } | undefined, want: { estimate: number; text: string; long: boolean } | null) => {
      if (!want) return expect(got).toBeUndefined();
      expect(got?.estimate).toBeCloseTo(want.estimate, 9);
      expect([got?.text, got?.long]).toEqual([want.text, want.long]);
    };
    for (const { cue, text, hint } of subs.hints) close(lengthHint(cue, text), hint);
    for (const { track, text, hint } of subs.added) close(addedHint(text, track), hint);
    for (const t of subs.titles) {
      expect(trackTitle({ id: "", file_name: "", role: t.role, label: t.label, cues: 1, ...(t.language ? { language: t.language } : {}) })).toBe(t.title);
    }
    const cue = { number: 2, startMs: 1000, endMs: 2000, text: "same words" };
    for (const { case: c, mark } of subs.changes) {
      const made = cueMark({ video: "m-v", track: "m-t", cue, edit: c.edit ?? undefined, text: c.text, note: c.note, spoken: c.spoken });
      expect(made ? { ...made, number: 1 } : null, JSON.stringify(c)).toEqual(mark && { ...mark, number: 1 });
    }
    for (const { mark, blob, cues, spoken, problem } of subs.problems) expect(kit.subtitleCueProblem(JSON.stringify(mark), JSON.stringify(blob), cues ? JSON.stringify(cues) : undefined, spoken) ?? null, JSON.stringify(mark)).toBe(problem);
    for (const { marks, problem } of subs.sends) {
      expect(kit.subtitleSendProblem(JSON.stringify(marks), JSON.stringify(subs.media), JSON.stringify(subs.table)) ?? null).toBe(problem);
    }
  });
});

describe("the server's list as the web shows it (fixtures/list-order/views.json)", () => {
  /** A row written `  id *`: its chat, depth, and whether it is elsewhere. */
  const read = (text: string): Wire.ListRow => {
    const id = text.trimStart();
    const elsewhere = id.endsWith(" *");
    return { topic: elsewhere ? id.slice(0, -2) : id, depth: (text.length - id.length) / 2, band: "live", ...(elsewhere ? { elsewhere } : {}) };
  };
  const written = (row: chat.TreeRow) => `${"  ".repeat(row.depth)}${row.topic.id}${row.elsewhere ? " *" : ""}`;
  /** A state holding these chats, `exited` ones exited, with `list`. */
  const holding = (ids: Iterable<string>, list: Wire.ChatList, fields: (id: string) => Partial<chat.ChatState["topics"][string]> = () => ({})): chat.ChatState => {
    const state = { ...chat.emptyState(), list, topics: {} as chat.ChatState["topics"] };
    for (const id of ids) state.topics[id] = { id, title: id, state: "idle", master: false, manager: false, read: 0, createdMs: 0, muted: false, kept: false, ephemeral: false, reloadPending: false, ...fields(id) } as chat.ChatState["topics"][string];
    return state;
  };
  const ids = (sections: string[][]) => new Set(sections.flat().map((r) => read(r).topic));

  it("hides exited chats in place", () => {
    for (const c of views.shown) {
      const list = { sections: c.sections.map((s) => ({ id: s.group, title: s.group, rows: s.rows.map(read) })) };
      const state = holding(ids(c.sections.map((s) => s.rows)), list, (id) => ({ group: c.groups[id], state: c.hidden.includes(id) ? "exited" : "idle" }));
      expect(chat.tree(state, "", false).sections.map((s) => s.rows.map(written)), c.name).toEqual(c.want);
    }
  });

  it("keeps a search's matches with the rows above and beneath them, as a project's page searches", () => {
    for (const c of views.matching) {
      const list = { sections: [{ id: "p", title: "p", rows: c.rows.map(read) }] };
      const state = holding(ids([c.rows]), list, (id) => ({ group: "p", title: c.matched.includes(id) ? `${id} hit` : id }));
      expect(chat.tree(state, "hit", true, { project: "p" }).sections.flatMap((s) => s.rows.map(written)), c.name).toEqual(c.want);
    }
  });

  it("marks as read over the list's nesting", () => {
    for (const c of views.covers) {
      const list = { master: c.master, sections: c.sections.map((rows, i) => ({ id: `s${i}`, title: `s${i}`, rows: rows.map(read) })) };
      const state = holding(new Set([c.master, ...ids(c.sections), ...c.everyone]), list);
      expect(chat.readCovers(state, c.chats, c.projects.map((i) => `s${i}`)), c.name).toEqual(c.want);
      expect(chat.readAll(state), c.name).toEqual(c.all);
    }
  });
});

describe("a chat's window", () => {
  it("starts and counts rows as iOS does", () => {
    const { messages, windows, counts } = fixture("window");
    const state = engineState(messages as Wire.Message[]);
    const options = (c: { showThinking: boolean }) => ({ showThinking: c.showThinking, showToolCalls: true, running: false });
    for (const c of windows) expect(chat.rows(state, undefined, { rows: c.rows, ...options(c) }).start, JSON.stringify(c)).toBe(c.start);
    for (const c of counts) expect(chat.rowCount(state, undefined, c.from, options(c)), JSON.stringify(c)).toBe(c.count);
  });
});

describe("a chat's rows", () => {
  it("draw as iOS's chat drew them", () => {
    const { chats, cases, counts } = fixture("rows");
    const states = new Map<string, chat.ChatState>((chats as { name: string; messages: Wire.Message[] }[]).map((c) => [c.name, engineState(c.messages)]));
    const view = (m: Message) => ({
      id: m.id, from: m.from, kind: m.kind, format: m.format, ts: m.ts, text: m.text, step: !!m.step, isThinking: !!m.thought,
      interrupted: !!m.interrupted, isStatus: !!m.isStatus, mayBeSpoken: !!m.mayBeSpoken, blobs: m.blobs.map((b) => b.id),
    });
    expect(cases.length).toBeGreaterThan(30);
    for (const c of cases) {
      const drawn = chat.rows(states.get(c.chat)!, undefined, { rows: c.rows, showThinking: c.showThinking, showToolCalls: c.showToolCalls, running: c.running });
      let index = 0;
      const rows = drawn.rows.map((row) => {
        const count = rowMessages(row).length;
        const messages = Array.from({ length: count }, (_, i) => index + i);
        index += count;
        return { id: row.id, messages };
      });
      expect(drawn.rows.flatMap(rowMessages).map((m) => m.id)).toEqual(drawn.shown.map((m) => m.id));
      const threads = drawn.shown.flatMap((m) => {
        if (!m.questionRun) return [];
        const receipt = m.questionRun[0].id !== m.id;
        return [{
          id: m.id,
          menus: m.questionRun.filter((r) => r.format === "question" && isResolvedMenu(r)).map((r) => r.id),
          replies: m.questionRun.filter((r) => !(r.format === "question" && isResolvedMenu(r))).map((r) => r.id),
          ending: m.resolution,
          receipt: receipt ? m.id : null,
        }];
      });
      const actual = {
        start: drawn.start, earlier: drawn.earlier,
        shown: drawn.shown.map(view), rows,
        status: drawn.status ? view(drawn.status) : null, threads,
        interrupted: [...drawn.interrupted].sort(),
      };
      const { expected, ...options } = c;
      expect(actual, JSON.stringify(options)).toEqual(expected);
    }
    for (const c of counts) {
      expect(chat.rowCount(states.get(c.chat)!, undefined, c.from, c), JSON.stringify(c)).toBe(c.count);
    }
  });
});

describe("a chat's days", () => {
  it("start at the reader's local midnights, from the oldest message's day to the one after the newest", () => {
    const at = (y: number, m: number, d: number, h: number) => new Date(y, m, d, h).getTime();
    const message = (ts: number) => ({ ts }) as Message;
    const starts = chat.dayStarts([message(at(2026, 9, 26, 1)), message(at(2026, 9, 24, 23)), message(at(2026, 9, 25, 12))]);
    expect(starts).toEqual([at(2026, 9, 24, 0), at(2026, 9, 25, 0), at(2026, 9, 26, 0), at(2026, 9, 27, 0)]);
    expect(chat.dayStarts([])).toEqual([]);
  });

  it("start at midnight again after a clock change at midnight, worked out forward or back", () => {
    const at = (d: number, h: number) => new Date(2026, 8, d, h, 30).getTime();
    const day = (d: number) => new Date(2026, 8, d).getTime();
    const message = (ts: number) => ({ ts }) as Message;
    expect(chat.dayStarts([message(at(5, 23)), message(at(7, 0))])).toEqual([day(5), day(6), day(7), day(8)]);
    chat.dayStarts([message(at(20, 0))]);
    expect(chat.dayStarts([message(at(5, 23)), message(at(7, 0))])).toEqual([day(5), day(6), day(7), day(8)]);
    for (const d of [5, 7, 8]) expect(new Date(day(d)).getHours()).toBe(0);
  });
});

describe("a running turn's live edits", () => {
  it("draw as cards in place of their tool lines", () => {
    const { cases } = fixture("live_edits");
    for (const c of cases) {
      const state = engineState(c.messages as Wire.Message[]);
      const drawn = chat.rows(state, undefined, { rows: 60, showThinking: true, showToolCalls: c.showToolCalls, showLiveDiffs: c.showLiveDiffs, running: true });
      const shown = drawn.shown
        .filter((m) => m.step)
        .map((m) => ({ id: m.id, text: m.text, edits: (m.edits ?? []).map((e) => e.key), paths: (m.edits ?? []).flatMap((e) => (e.files ?? []).map((f) => f.path)) }));
      expect(shown, c.name).toEqual(c.expected.shown);
    }
  });

  it("move by delta: new responses, new edits, and a status alone", () => {
    const { delta } = fixture("live_edits");
    const [state] = chat.apply(engineState([delta.before as Wire.Message]), delta.frame);
    const held = chat.find(state, undefined, delta.before.id)!;
    expect((held.edits ?? []).map((e) => [e.key, e.status, (e.files ?? []).length])).toEqual(delta.expected.edits);
    expect(held.responses).toEqual(delta.expected.responses);
  });
});

describe("a running turn's parts", () => {
  it("keep text, tool lines, and edit cards in the order they were made", () => {
    const { cases } = fixture("tool_parts");
    for (const c of cases) {
      const state = engineState(c.messages as Wire.Message[]);
      const drawn = chat.rows(state, undefined, {
        rows: 60,
        showThinking: true,
        showToolCalls: c.showToolCalls,
        showLiveDiffs: c.showLiveDiffs,
        running: true,
      });
      const parts = drawn.shown.filter((m) => m.step).map((m) => m.parts ?? []);
      expect(parts, c.name).toEqual(c.expected.parts);
    }
  });
});

describe("what a chat shows of the agent's work", () => {
  const transcript = fixture("transcript") as {
    cases: { name: string; mode: chat.ViewMode; running?: boolean; thinking?: boolean; messages: Wire.Message[]; expected: { parts: { kind: string; text: string; run?: { label: string } }[] }[] }[];
    questions: { name: string; question: Wire.Question; buttons?: boolean; options: unknown[]; submitsOnPick: boolean }[];
    plans: { name: string; progress: Wire.Progress; expected: unknown }[];
    queued: { name: string; running: boolean; deliversNow: boolean; messages: Wire.Message[]; queue?: Wire.Queue; expected: { cards: { id: string; actions: string[] }[]; paused: boolean } }[];
  };
  const snapshot = (messages: Wire.Message[], extra: object = {}) =>
    chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", groups: [], topics: [], root_read: "0", queues: [], features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 }, messages, ...extra })[0];

  it("folds tool calls into runs, by mode", () => {
    for (const c of transcript.cases) {
      const drawn = chat.rows(snapshot(c.messages), undefined, { rows: 60, showThinking: c.thinking ?? false, showToolCalls: true, running: c.running ?? false, mode: c.mode });
      const shown = drawn.shown.map((m) => (m.parts ?? []).map((p) => ({ kind: p.kind, text: p.text, label: p.run?.label })));
      const expected = c.expected.map((m) => m.parts.map((p) => ({ kind: p.kind, text: p.text, label: p.run?.label })));
      expect(shown, c.name).toEqual(expected);
    }
  });

  it("numbers a live question's options on its look", () => {
    for (const c of transcript.questions) {
      const message = { id: "1", from: "agent", ts: 1, kind: "text", format: "question", text: "Per key or per IP?", rev: 1, question: c.question, ...(c.buttons === false ? {} : { buttons: [[{ text: "Per key", data: "q:1:0" }]] }) } as unknown as Wire.Message;
      const look = chat.rows(snapshot([message]), undefined, { rows: 60, showThinking: false, showToolCalls: true, running: false }).looks.get("1");
      expect(look?.options ?? [], c.name).toEqual(c.options);
      expect(look?.submitsOnPick ?? false, c.name).toBe(c.submitsOnPick);
    }
  });

  it("reads a plan as one bar", () => {
    for (const c of transcript.plans) {
      const state = snapshot([], { progress: [{ topic: "t", progress: c.progress }] });
      expect(chat.planBar(state, "t"), c.name).toEqual(c.expected ?? undefined);
    }
  });

  it("shows waiting messages and the queue as cards", () => {
    for (const c of transcript.queued) {
      const messages = c.messages.map((m) => ({ ...m, topic: "t" }));
      const state = snapshot(messages, { queues: c.queue ? [c.queue] : [] });
      const queued = chat.queued(state, "t", c.running, c.deliversNow);
      expect(queued.paused, c.name).toBe(c.expected.paused);
      expect(queued.cards.map((card) => [card.id, card.actions]), c.name).toEqual(c.expected.cards.map((card) => [card.id, card.actions]));
    }
  });
});
