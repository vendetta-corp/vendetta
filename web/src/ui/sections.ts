// The list's sections as the screens read them, and how the project tree is arranged by them.
import { useEffect, useState } from "react";
import * as chat from "../kit/chatState";
import { subtrees, withRows } from "../kit/chatState";
import { type Topic, countedState, waitsOnOwner } from "../kit/models";
import type { Section, SectionKind, Sections } from "../kit/lists";
import { sectionsNow } from "../model/sections";
import { useApp } from "../model/store";

/** The sections of the list by state (or project), recomputed when a chat changes and when a snooze runs out. */
export function useSections(view: "state" | "project" = "state"): Sections {
  const state = useApp((s) => s.view);
  const { sections, until } = sectionsNow(view, state);
  // The next snooze to end brings its chat back: look again then, never on a clock.
  const [, again] = useState(0);
  useEffect(() => {
    if (until === Infinity) return;
    const timer = setTimeout(() => again((n) => n + 1), Math.max(0, until - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [until]);
  return sections;
}

/** The section of one kind, if the list has it. */
export const sectionOf = (sections: Sections, kind: SectionKind): Section | undefined => sections.sections.find((s) => s.kind === kind);

/** Snoozed or settled by the owner or by a rule, as against an ended chat that is merely over. */
const parked = (topic: Topic | undefined, now: number) => !!topic && (!!topic.settled || (topic.snoozedUntilMs ?? 0) > now);

/**
 * The project tree as the kit orders By project: each project's Needs you blocks first, and the blocks
 * of snoozed and settled chats left out; those follow as the kit's folded sections. Teams, pins and Chats stay as the tree has them.
 * An ended chat nobody settled keeps its place, so a failed start and its Retry stay in view.
 */
export function arrangeProjects(state: Pick<chat.ChatState, "topics">, tree: chat.Tree, sections: Sections, now = Date.now()): { tree: chat.Tree; away: Section[] } {
  const away = sections.sections
    .filter((s) => s.kind === "snoozed" || s.kind === "settled")
    .map((s) => {
      const rows = s.rows.filter((r) => parked(state.topics[r.topic], now));
      return { ...s, rows, count: rows.length };
    })
    .filter((s) => s.rows.length > 0);
  const kit = new Map(sections.sections.filter((s) => s.kind === "project").map((s) => [s.id, s]));
  return {
    away,
    tree: {
      ...tree,
      sections: tree.sections.map((section) => {
        if (!kit.has(section.id)) return section;
        const listed = new Set(kit.get(section.id)!.rows.map((r) => r.topic));
        // As the kit orders a project: blocks that need the owner first, the rest as they were.
        const asks = (block: chat.TreeRow[]) => block.some((row) => waitsOnOwner(countedState(row.topic)) && !parked(row.topic, now));
        const kept = subtrees(section.rows).filter((block) => listed.has(block[0].topic.id) || block.some((row) => !parked(row.topic, now)));
        const blocks = [...kept.filter(asks), ...kept.filter((block) => !asks(block))];
        return withRows(section, blocks.flat());
      }),
    },
  };
}

/** A section's chats as the flat list draws them; the Master is not among them. */
export function flatTopics(state: Pick<chat.ChatState, "topics">, section: Section): Topic[] {
  return section.rows.flatMap((r) => (state.topics[r.topic] && !state.topics[r.topic].master ? [state.topics[r.topic]] : []));
}
