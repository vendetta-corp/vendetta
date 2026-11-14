// The `usage` element: the app's usage summary, the Master's plan limits; it opens the usage dialog.
import { useCallback, useEffect, useMemo, useState } from "react";
import { type AgentInfo, shortLimit } from "../../kit/usage";
import { store, useApp } from "../../model/store";
import { providerName } from "../common";
import { Meter, UsageDialog } from "../Usage";

export function UsagePart() {
  const topics = useApp((s) => s.state.topics);
  const topic = useMemo(() => (topics ? store.masterTopic : undefined), [topics]);
  const [info, setInfo] = useState<AgentInfo>();
  const [open, setOpen] = useState(false);
  const linked = useApp((s) => s.link.kind === "online");
  useEffect(() => {
    if (!topic || !linked) return;
    let alive = true;
    const load = async () => {
      const result = await store.agentInfo(topic, true);
      if (alive && "info" in result) setInfo(result.info);
    };
    void load();
    const timer = setInterval(load, 120_000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [topic, linked]);
  const close = useCallback(() => setOpen(false), []);
  if (!info || !topic) return null;
  const limits = info.limits.slice(0, 2);
  return (
    <>
      <button type="button" className="dash-strip__part dash-usage" onClick={() => setOpen(true)} aria-label="Usage">
        <span className="dash-strip__label">{providerName(info.provider)}</span>
        {limits.length ? (
          limits.map((limit, index) => {
            const percent = Math.round(limit.usedPercent);
            return (
              <span key={`${limit.name}-${index}`} className="dash-usage__limit">
                <Meter percent={percent} label={limit.name} text={`${percent}% used`} />
                <span className="num">{percent}%</span>
                <span className="dash-strip__faint">{shortLimit(limit)}</span>
              </span>
            );
          })
        ) : (
          <span className="dash-strip__faint">{info.supported ? "No limits recorded" : "Usage not readable"}</span>
        )}
      </button>
      {open && <UsageDialog topic={topic} onClose={close} />}
    </>
  );
}
