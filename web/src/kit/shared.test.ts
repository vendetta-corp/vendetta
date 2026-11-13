// Replays fixtures/kit through the web's own functions, which call the shared
// Rust kit: the cases are what the iOS kit did, so both apps and the server agree.
import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { type SlashCommand, matchCommands, slashQuery, sourceBadge } from "./commands";
import { blocks } from "./markdown";
import { type Mention, insertMention, mentionMatches, mentionRefs, typingMention } from "./mentions";
import { speakable } from "./rust";

const files = import.meta.glob("../../../fixtures/kit/*.json", { eager: true, import: "default" });
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fixture = (name: string): any => files[`../../../fixtures/kit/${name}.json`];

describe("the shared kit's cases", () => {
  it("reads replies aloud", () => {
    const cases: { text: string; spoken: string }[] = fixture("speakable");
    expect(cases.length).toBeGreaterThan(0);
    for (const { text, spoken } of cases) expect(speakable(text), JSON.stringify(text)).toBe(spoken);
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
});
