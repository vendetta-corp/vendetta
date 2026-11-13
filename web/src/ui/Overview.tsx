// What the overview shows beside the dashboard's lanes: the notices that need
// the owner (schedule problems, project files waiting), and the reads that keep it current.
import { useEffect } from "react";
import { problemLabel } from "../kit/overview";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { ProjectBar, cx } from "./common";

/** What a project file the overview lists needs from the owner. */
function fileLine(file: Wire.ProjectFile): string {
  const pending = file.pending?.length ?? 0;
  if (file.state === "untrusted" && file.error) return `muxscope.toml does not check; fix it before trusting its folder: ${file.error}`;
  if (file.state === "untrusted") return "muxscope.toml waits for you to trust its folder";
  if (file.state === "invalid") return `muxscope.toml is invalid${file.error ? `: ${file.error}` : ""}`;
  if (file.state === "missing") return "muxscope.toml is missing; what it declared runs on";
  return `${pending} added to muxscope.toml wait${pending === 1 ? "s" : ""} for your approval`;
}

/** Rereads the overview when any agent changes, and each minute for the clock-driven parts. */
export function useOverview() {
  const linked = useApp((s) => s.link.kind === "online");
  const topics = useApp((s) => s.state.topics);
  useEffect(() => {
    if (!linked) return;
    const timer = setTimeout(() => store.refreshOverview(), 300);
    return () => clearTimeout(timer);
  }, [linked, topics]);
  useEffect(() => {
    const timer = setInterval(() => store.refreshOverview(), 60_000);
    return () => clearInterval(timer);
  }, []);
}

/** Schedules whose last run needs the owner, and project files waiting for them; nothing when there are none. */
export function Notices({ overview }: { overview: Wire.Overview }) {
  const problems = overview.schedules.problems;
  const files = overview.project_files ?? [];
  if (!problems.length && !files.length) return null;
  return (
    <ul className="dash-notices" aria-label="Notices">
      {problems.map((schedule) => (
        <li key={`schedule-${schedule.id}`}>
          <a className="dash-notice" href={`#/schedule/${encodeURIComponent(schedule.id)}`}>
            <span className="dash-notice__kicker tone-alarm-text">{problemLabel[schedule.problem ?? "failed"]}</span>
            <span className="dash-notice__text">{schedule.prompt || schedule.id}</span>
            {schedule.project && (
              <span className="dash-notice__meta">
                <ProjectBar project={schedule.project} small />
                {schedule.project}
              </span>
            )}
          </a>
        </li>
      ))}
      {files.map((file) => (
        <li key={`file-${file.folder}`}>
          <a className="dash-notice" href={`#/project/${encodeURIComponent(file.project)}`}>
            <span className={cx("dash-notice__kicker", file.error ? "tone-alarm-text" : "tone-ask-text")}>{file.project}</span>
            <span className="dash-notice__text">{fileLine(file)}</span>
          </a>
        </li>
      ))}
    </ul>
  );
}
