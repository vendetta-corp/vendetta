// A request the server refused as busy ran nothing (docs/app-protocol.md): a
// read is asked again after these pauses; a change never is, the person retries it.

/** Pauses before each new attempt of a read refused as busy: about ten seconds in all. */
export const BUSY_RETRY_MS = [500, 1000, 2000, 2500, 4000] as const;

/** Requests that only read, by kind and action: safe to ask again. */
const READS: Record<string, readonly string[]> = {
  agents: ["history", "projects", "options", "project_files", "overview", "info", "commands", "team_choices"],
  schedule: ["list", "history", "preview"],
  task: ["list"],
  people: ["list", "overview"],
  sharing: ["sources", "search"],
  shares: ["list"],
  projects: ["list"],
  jobs: ["list"],
  notes: ["people"],
  page: ["open", "load"],
};

export function isRead(kind: string, action = ""): boolean {
  return READS[kind]?.includes(action) ?? false;
}
