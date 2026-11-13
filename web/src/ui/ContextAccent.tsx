// The accent follows the project or team on screen (Settings > Match project colors).
import { useEffect } from "react";
import { contextAccent } from "../kit/accent";
import { managerColor } from "../kit/colors";
import type { Topic } from "../kit/models";
import { groupTitle } from "../kit/sharing";
import { type Route, useApp } from "../model/store";
import { useBoardColors } from "./common";

type Topics = Readonly<Record<string, Pick<Topic, "manager" | "managers" | "group">>>;

/** The board colour `route` takes the accent from: a chat's team, else its project; a project's own pages, that project. */
export function accentIndex(route: Route, topics: Topics, projectOf: (topic: string) => string | undefined, colors: Map<string, number>): number | undefined {
  const color = (project?: string) => (project === undefined ? undefined : colors.get(project));
  switch (route.kind) {
    case "topic": {
      const topic = route.topic ? topics[route.topic] : undefined;
      if (!route.topic || !topic) return undefined;
      const team = topic.manager ? route.topic : topic.managers?.[0];
      if (team) return managerColor(team, color(projectOf(team)));
      return color(projectOf(route.topic));
    }
    case "project":
      return color(route.project);
    case "tasks":
    case "schedules":
      return route.kind === "tasks" && route.task ? undefined : color(route.project);
    default:
      return undefined;
  }
}

/** Sets or clears the context accent on the document, both themes' values, which CSS picks between. */
export function applyContextAccent(index: number | undefined) {
  const root = document.documentElement;
  const props = ["--ctx-light", "--ctx-dark", "--ctx-on-light", "--ctx-on-dark"];
  if (index === undefined) {
    delete root.dataset.context;
    for (const p of props) root.style.removeProperty(p);
    return;
  }
  const a = contextAccent(index);
  [a.light, a.dark, a.onLight, a.onDark].forEach((v, i) => root.style.setProperty(props[i], v));
  root.dataset.context = String(index);
}

export function ContextAccent() {
  const on = useApp((s) => s.matchProjects);
  const colors = useBoardColors();
  const index = useApp((s) => {
    if (!s.matchProjects) return undefined;
    const projectOf = (id: string) => {
      const group = s.state.topics[id]?.group;
      return group && s.state.groups[group] ? groupTitle(s.state.groups[group]) : undefined;
    };
    return accentIndex(s.route, s.state.topics, projectOf, colors);
  });
  useEffect(() => {
    applyContextAccent(on ? index : undefined);
    return () => applyContextAccent(undefined);
  }, [on, index]);
  return null;
}
