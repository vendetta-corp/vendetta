// Replays fixtures/kit through the web's own functions, which call the shared
// Rust kit: the cases are what the iOS kit did, so both apps and the server agree.
import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { cardOf, groupPlaces } from "./approval";
import { type SlashCommand, matchCommands, slashQuery, sourceBadge } from "./commands";
import { blocks } from "./markdown";
import * as kit from "./rust";
import { type Mention, insertMention, mentionMatches, mentionRefs, queuedEdited, queuedShown, typingMention } from "./mentions";
import { markSummary, markTime, simplified, strokeBounds } from "./marks";
import { parseRuns } from "./schedules";
import { type Message, elapsedText, kindOf, originLabel, parseToolLine, rowMessages, withoutTools } from "./models";
import { isResolvedMenu } from "./question";
import type * as Wire from "./wire";
import { countdown } from "./timers";
import { addedHint, cueMark, cueProblem, cueSendProblem, lengthHint, normalized } from "./cues";
import { parseVtt, trackTitle } from "./vtt";
import { arrange } from "./support";
import { engineMessage, engineState } from "../test/messages";
import { type Job, type LoginTarget, inputBlocked, jobSteps, jobTitle, plainJobFailure, targetName, tokens } from "./sharing";

const files = import.meta.glob("../../../fixtures/kit/*.json", { eager: true, import: "default" });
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

  it("leaves a response's text without its tool calls", () => {
    const cases: { text: string; without: string }[] = fixture("tool_calls");
    expect(cases.length).toBeGreaterThan(0);
    for (const { text, without } of cases) expect(withoutTools(text), JSON.stringify(text)).toBe(without);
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
    const { kinds, lines } = fixture("tool_kinds") as { kinds: Record<string, string>; lines: { line: string; name: string | null; detail: string | null }[] };
    for (const [name, kind] of Object.entries(kinds)) expect(kindOf(name), name).toBe(kind);
    for (const { line, name, detail } of lines) {
      const call = parseToolLine(line);
      expect(call?.name ?? null, line).toBe(name);
      expect(call?.detail ?? null, line).toBe(detail);
    }
  });

  it("folds approval cards' commands and edits and groups them in runs", () => {
    const { cards, groups } = fixture("approvals") as { cards: { approval: Wire.Approval; card: unknown }[]; groups: { approvals: boolean[]; places: string[] }[] };
    expect(cards.length).toBeGreaterThan(0);
    for (const { approval, card } of cards) expect(cardOf(approval), approval.tool).toEqual(card);
    for (const { approvals, places } of groups) expect(groupPlaces(approvals.map((a) => (a ? { approval: { tool: "Bash" } } : {})))).toEqual(places);
  });

  it("splits Markdown into blocks", () => {
    for (const { text, blocks: expected } of fixture("markdown")) expect(blocks(text), JSON.stringify(text)).toEqual(expected);
  });

  it("finds what Foundation finds", () => {
    const { texts, queries } = fixture("search") as { texts: string[]; queries: { query: string; found: boolean[] }[] };
    for (const { query, found } of queries) {
      const q = chat.fold(query);
      texts.forEach((text, i) => expect(chat.fold(text).includes(q), `${query} in ${text}`).toBe(found[i]));
    }
  });

  it("types, inserts, matches, and references mentions", () => {
    const cases = fixture("mentions");
    for (const { text, term } of cases.typing) expect(typingMention(text), text).toBe(term ?? undefined);
    const mention = (name: string, details: string[] = [], kind: Mention["kind"] = "agent", id = "x"): Mention => ({ kind, id, name, details });
    for (const { name, text, result } of cases.inserted) expect(insertMention(mention(name), text)).toBe(result);
    for (const { fields, term, matches } of cases.matches) expect(mentionMatches(mention(fields[0], [fields[1]]), term), `${fields} ${term}`).toBe(matches);
    for (const { text, mentions, named } of cases.references) {
      const list = (mentions as { kind: Mention["kind"]; id: string; name: string }[]).map((m) => mention(m.name, [], m.kind, m.id));
      expect(mentionRefs(text, list)).toEqual(named);
    }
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

  it("shows a team update with each member in a line, and Muxscope's prompts as Markdown", () => {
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
  it("words jobs, machines, shares, and the Claude login", () => {
    const people = fixture("people");
    for (const { job, title, progress } of people.jobs as { job: Job; title: string; progress: { title: string; status: string }[] }[]) {
      expect(jobTitle(job), JSON.stringify(job)).toBe(title);
      expect(jobSteps(job).map((s) => ({ title: s.label, status: s.state })), JSON.stringify(job)).toEqual(progress);
    }
    for (const { kind, error, plain } of people.failures) expect(plainJobFailure(kind, error ?? "")).toBe(plain);
    for (const { linked, composer } of people.shared) expect(inputBlocked({ by: "Georgi", state: linked ? "linked" : "unreachable" }) ?? null).toBe(composer);
    for (const t of people.targets as { id: string; instance: string | null; machine: string | null; title: string }[]) {
      const target = { id: t.id, kind: "machine", ...(t.instance ? { instance: t.instance } : {}), ...(t.machine ? { machine: t.machine } : {}) } as LoginTarget;
      expect(targetName(target, (n) => (n === "ana" ? "Ana B" : n))).toBe(t.title);
    }
    for (const { count, text } of people.tokens) expect(tokens(count)).toBe(text);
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
    for (const { mark, blob, cues, spoken, problem } of subs.problems) expect(cueProblem(mark, blob, cues ?? undefined, spoken) ?? null, JSON.stringify(mark)).toBe(problem);
    for (const { marks, problem } of subs.sends) {
      expect(cueSendProblem(marks, subs.media, subs.table) ?? null).toBe(problem);
    }
  });
  it("builds the chat list, project pages, pins, searches, and Simple's lists", () => {
    const { groups, pins, searches, cases } = fixture("tree");
    for (const { topics, results } of cases) {
      const state = chat.emptyState();
      for (const g of groups) state.groups[g.id] = { id: g.id, name: g.name };
      for (const t of topics)
        state.topics[t.id] = { id: t.id, title: t.title, state: t.state, group: t.group, master: !!t.master, manager: false, ...(t.managers?.length ? { managers: t.managers } : {}), read: 0, createdMs: t.created, muted: false, kept: false, ephemeral: false, reloadPending: false, ...(t.declared ? { declared: { folder: "/f", id: t.id, paused: false } } : {}) };
      const flat = (rows: chat.TreeRow[]) => rows.map((r) => ({ id: r.topic.id, depth: r.depth }));
      const sections = (tree: chat.Tree) => tree.sections.map((s) => ({ id: s.id, title: s.title, rows: flat(s.rows) }));
      for (const result of results) {
        const q = result.query;
        const tree = chat.tree(state, q.filter, q.exited, { starting: q.starting, project: q.project ?? undefined });
        expect(sections(tree), JSON.stringify(q)).toEqual(result.sections);
        expect(tree.master?.id ?? null).toBe(result.master);
        pins.forEach((p: { projects: string[]; chats: string[] }, i: number) => expect(sections(arrange(tree, p))).toEqual(result.pinned[i]));
        const searched = [...result.searched];
        tree.sections.forEach((section, i) => {
          for (const query of searches) expect(flat(chat.matchingRows(section.rows, query)), query).toEqual(searched.shift());
          const { live, ended } = chat.liveAndEnded(section.rows);
          expect({ live: flat(live), ended: flat(ended) }).toEqual(result.live[i]);
          const { shown, hidden } = chat.simpleChats(state, section);
          expect(shown.map((t) => t.id)).toEqual(result.simple[i].shown);
          expect(hidden.length).toBe(result.simple[i].hidden);
        });
      }
    }
  });
});

describe("a chat's window", () => {
  it("starts and counts rows as iOS does", () => {
    const { messages, windows, counts } = fixture("window");
    const state = engineState(messages as Wire.Message[]);
    const options = (c: { showThinking: boolean; folding: boolean }) => ({ showThinking: c.showThinking, showToolCalls: true, foldResponses: c.folding, running: false });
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
    expect(cases.length).toBeGreaterThan(50);
    for (const c of cases) {
      const drawn = chat.rows(states.get(c.chat)!, undefined, { rows: c.rows, showThinking: c.showThinking, showToolCalls: c.showToolCalls, foldResponses: c.foldResponses, running: c.running });
      let index = 0;
      const rows = drawn.rows.map((row) => {
        const count = rowMessages(row).length;
        const messages = Array.from({ length: count }, (_, i) => index + i);
        index += count;
        return { id: row.id, folded: "responses" in row, messages };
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
        working: drawn.working < 0 ? null : drawn.working,
      };
      const { expected, ...options } = c;
      expect(actual, JSON.stringify(options)).toEqual(expected);
    }
    for (const c of counts) {
      expect(chat.rowCount(states.get(c.chat)!, undefined, c.from, c), JSON.stringify(c)).toBe(c.count);
    }
  });
});
