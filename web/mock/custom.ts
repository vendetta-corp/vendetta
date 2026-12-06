// A world from outside the repository. MOCK_WORLD names a module whose default
// export arranges the mock: it gets the mock's own modules and `custom`, changes
// their state, and sets the hooks below where the mock would answer from its test
// fixtures. It also gets `load(NAME)`, the mock's module NAME, for its test hooks. `beats` are that world's scripted moments, run by POST /beat/NAME.

import type { J } from "./base";

export const custom: {
  /** `agent_info` for a chat, in place of the fixtures'. */
  agentInfo?: (topic: string, at: number) => J | undefined;
  /** What a running agent's overview card says last. */
  runningLine?: (topic: string) => string | undefined;
  /** A schedule's runs, in place of the fixtures'. */
  scheduleHistory?: (id: string) => J[] | undefined;
  /** A schedule's next run and its cron in words. */
  timing?: (record: J) => { next_run: string | null; description: string | null } | undefined;
  /** Takes a turn over: true when the world answers the prompt itself. */
  turn?: (topic: string, prompt: string) => boolean;
  /** A voice note's transcript. */
  transcript?: (topic: string | null) => string | undefined;
  /** Plugin UI contributions of the world's own plugins, and their pages. */
  contributions?: () => J[];
  page?: (plugin: string, page: string) => { title: string; root: string; nodes: Record<string, J> } | undefined;
  /** People and sharing as the world has them: gets a copy of fixtures/kit/people_overview.json, returns the one to use. */
  people?: (fixture: J) => J;
  /** Any plugin page as built, before it is sent: the world's names in place of the fixtures'. */
  pageFilter?: (plugin: string, page: string, built: { title: string; root: string; nodes: Record<string, J> }) => { title: string; root: string; nodes: Record<string, J> };
  /** This device's name, as Settings shows it. */
  device?: string;
  beats: Record<string, (params: URLSearchParams, body: string) => unknown>;
} = { beats: {} };
