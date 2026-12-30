// One tool-call line inside a shown response: expands on demand via `tool_detail`
// to show its input as labelled fields, capped tail output, status, and truncation notes.
import { AlertCircle, Check, ChevronRight, Loader2 } from "lucide-react";
import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { parseToolLine } from "../kit/models";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { HoldPlace } from "./chat/holdPlace";
import { cx } from "./common";
import { ToolLine } from "./Markdown";
import { ToolInput } from "./ToolInput";

/** Text as a program wrote it, plain, under its label; `cut` says what is missing. `follows`: it stays at its end as it grows, until scrolled up. */
export function PlainSection({ label, text, cut, follows = false }: { label: string; text: string; cut?: string | false; follows?: boolean }) {
  const box = useRef<HTMLPreElement>(null);
  const atEnd = useRef(true);
  useLayoutEffect(() => {
    if (follows && atEnd.current && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [follows, text]);
  return (
    <div className="tool-call__section" data-section={label.toLowerCase()}>
      <div className="tool-call__label">
        <span>{label}</span>
        {cut && <span className="tool-call__truncated">{cut}</span>}
      </div>
      <pre
        ref={box}
        className="tool-call__code"
        onScroll={({ currentTarget: at }) => {
          atEnd.current = at.scrollHeight - at.scrollTop - at.clientHeight < 8;
        }}
      >
        <code>{text}</code>
      </pre>
    </div>
  );
}

export function ToolCallPart({ text, toolKey, topic }: { text: string; toolKey?: string; topic?: string }) {
  const call = parseToolLine(text);
  const name = call?.name ?? text;
  const summary = call?.detail;

  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [detail, setDetail] = useState<Wire.ToolDetail | null | undefined>(() =>
    toolKey ? store.cachedToolDetail(topic, toolKey) : undefined,
  );
  const seq = useRef(0);

  useEffect(() => {
    seq.current += 1;
    setOpen(false);
    setLoading(false);
    setDetail(toolKey ? store.cachedToolDetail(topic, toolKey) : undefined);
  }, [toolKey, topic]);

  useEffect(() => () => {
    seq.current += 1;
  }, []);

  // In All every tool call shows its input and output.
  const everything = useApp((s) => s.chatMode === "all");
  // Opened by All, it closes again with it; one the owner opened or closed stays as they left it.
  const autoOpened = useRef(false);
  useEffect(() => {
    if (!toolKey) return;
    if (everything) {
      autoOpened.current = true;
      void expandRef.current();
    } else if (autoOpened.current) {
      autoOpened.current = false;
      seq.current += 1;
      setOpen(false);
      setLoading(false);
    }
  }, [everything, toolKey, topic]);

  const expandRef = useRef<() => Promise<void>>(async () => {});
  const holdPlace = useContext(HoldPlace);
  const line = useRef<HTMLButtonElement>(null);

  if (!toolKey) {
    return (
      <div className="tool-call is-static">
        <ToolLine name={name} detail={summary} described={call?.described} />
      </div>
    );
  }

  const expand = async () => {
    setOpen(true);
    const cached = store.cachedToolDetail(topic, toolKey);
    // Keep cached ok/failed/unavailable replies for the open chat; re-fetch running calls on re-expand.
    if (cached !== undefined && cached?.status !== "running") {
      setDetail(cached);
      return;
    }
    if (cached?.status === "running") {
      setDetail(cached);
    }
    const req = ++seq.current;
    setLoading(true);
    const fetched = await store.fetchToolDetail(topic, toolKey);
    if (seq.current !== req) return;
    // It may come long after the press held the chat's place.
    if (!autoOpened.current && line.current) holdPlace?.(line.current);
    setLoading(false);
    setDetail(fetched);
  };
  expandRef.current = expand;
  const toggle = async () => {
    autoOpened.current = false;
    if (open) {
      seq.current += 1;
      setOpen(false);
      setLoading(false);
      return;
    }
    await expand();
  };

  const status = detail?.status;

  return (
    <section
      className={cx("tool-call", open && "is-open", status && `is-${status}`)}
      data-tool-key={toolKey}
      data-status={status}
    >
      <button
        ref={line}
        type="button"
        className="tool-call__toggle"
        aria-expanded={open}
        onClick={() => void toggle()}
      >
        <ToolLine name={name} detail={summary} described={call?.described} />
        {loading ? (
          <span className="tool-call__status is-loading" aria-label="Loading">
            <Loader2 size={12} className="spin" aria-hidden />
          </span>
        ) : status === "running" ? (
          <span className="tool-call__status is-running" title="Tool call running">
            Running
          </span>
        ) : status === "ok" ? (
          <span className="tool-call__status is-ok" title="Tool call completed" aria-label="Completed">
            <Check size={12} aria-hidden />
          </span>
        ) : status === "failed" ? (
          <span className="tool-call__status is-failed" title="Tool call failed">
            <AlertCircle size={12} aria-hidden />
            Failed
          </span>
        ) : null}
        <ChevronRight size={14} className={cx("tool-call__chevron", open && "is-open")} aria-hidden />
      </button>
      {open && (
        <div className="tool-call__panel">
          {loading && !detail ? (
            <div className="tool-call__loading" role="status">
              <Loader2 size={12} className="spin" aria-hidden />
              <span>Loading details…</span>
            </div>
          ) : detail === null ? (
            <p className="tool-call__unavailable">Details unavailable</p>
          ) : detail ? (
            <>
              {detail.input.length > 0 && (
                <div className="tool-call__section" data-section="input">
                  <div className="tool-call__label">
                    <span>Input</span>
                    {detail.input_truncated && <span className="tool-call__truncated">Input truncated</span>}
                  </div>
                  <ToolInput fields={detail.input} />
                </div>
              )}
              {detail.output !== undefined && (
                <PlainSection label="Output" text={detail.output} cut={detail.output_truncated && "Output truncated"} />
              )}
              {detail.input.length === 0 && detail.output === undefined && (
                <p className="tool-call__unavailable">
                  {detail.status === "running" ? "Running…" : "No details"}
                </p>
              )}
            </>
          ) : null}
        </div>
      )}
    </section>
  );
}
