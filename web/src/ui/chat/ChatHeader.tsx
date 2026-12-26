// A chat's title bar. At its left the agent's state, name and where it runs: one button, which opens what there
// is to know of the agent. At its right how much of the chat shows, search, the side panel and the chat's actions.
import { ArrowUpRight, ChevronDown, MoreHorizontal, PanelRightClose, PanelRightOpen, Play, Search, TriangleAlert, X } from "lucide-react";
import { useCallback, useRef, useState } from "react";
import { type Topic, startable } from "../../kit/models";
import { type ChatAction as ShareAction } from "../../kit/sharing";
import { type HistoryEntry } from "../../kit/support";
import { type ChatMode, store } from "../../model/store";
import { Button, ChatMarks, ChatPicture, type Confirmation, Menu, type MenuItem, PlaceLine, Segmented, Spinner, type useMenu, failedStart, marksSay, usePlace, useShown, TopicGlyph, cx } from "../common";
import { usePhone } from "../viewport";
import { AgentInfoWindow } from "./AgentInfo";

export function ChatHeader({
  topic,
  info,
  name,
  provider,
  away,
  busy,
  starting,
  stoppedEntry,
  can,
  command,
  beside,
  inspector,
  inspectorRoom,
  chatMode,
  finding,
  onToggleFinding,
  onUsage,
  onChanges,
  onConfirm,
  menu,
  menuItems,
  barBadge,
  updateLabel,
}: {
  topic?: string;
  info?: Topic;
  name: string;
  provider?: string;
  away: boolean;
  busy?: string;
  starting: boolean;
  stoppedEntry?: HistoryEntry;
  can: (action: ShareAction) => boolean;
  command?: "column";
  beside?: { onClose?: () => void };
  inspector: boolean;
  inspectorRoom: boolean;
  chatMode: ChatMode;
  finding: string | null;
  onToggleFinding: () => void;
  /** Every figure of its usage, beside the chat or in a dialog. */
  onUsage: () => void;
  /** Its changes, where there is room beside the chat. */
  onChanges?: () => void;
  onConfirm: (c: Confirmation) => void;
  menu: ReturnType<typeof useMenu>;
  menuItems: MenuItem[];
  barBadge: boolean;
  updateLabel?: string;
}) {
  const place = usePlace(info);
  const phone = usePhone();
  const { state, dimmed } = useShown(info);
  const title = useRef<HTMLButtonElement>(null);
  const block = useRef<HTMLDivElement>(null);
  const [about, setAbout] = useState<string>();
  const open = !!topic && about === topic;
  const close = useCallback((refocus: boolean) => {
    setAbout(undefined);
    if (refocus) title.current?.focus({ preventScroll: true });
  }, []);

  const failed = failedStart(info);

  return (
    <header className="chat__head">
      <div className={cx("chat__title", dimmed && "is-dimmed")} ref={block}>
        {info && <span className="chat__glyph"><TopicGlyph topic={info} state={state} /></span>}
        <div className="chat__lines">
          <div className="chat__name">
            {info ? (
              <>
                <ChatPicture avatar={info.avatar} />
                <h1>
                  {/* The button's own area is the whole block, its state, marks and place included, so its tooltip says what the marks mean. */}
                  <button ref={title} type="button" dir="auto" className="chat__about" aria-haspopup="dialog" aria-expanded={open} title={[`${name}: host, model, usage, team`, ...marksSay(info)].join("\n")} onPointerEnter={() => void (store.launchOptions || store.refreshLaunchOptions())} onClick={() => (open ? close(false) : setAbout(topic))}>
                    {name}
                  </button>
                </h1>
                <ChatMarks topic={info} untitled only={phone ? "muted" : undefined} />
                {failed ? (
                  <TriangleAlert size={14} className="chat__busy tone-alarm-text" aria-label={failed} />
                ) : (
                  busy && <Spinner size={13} label={busy} className="chat__busy" />
                )}
                <ChevronDown size={14} className="chat__chevron" aria-hidden />
              </>
            ) : (
              <h1>{name}</h1>
            )}
          </div>
          {info ? (
            <span className="place-marks">
              <PlaceLine parts={place} provider={provider} className="chat__place" />
              {phone && <ChatMarks topic={info} untitled only="stays" />}
            </span>
          ) : (
            <span className="place chat__place">Vendetta commands</span>
          )}
        </div>
      </div>
      {command === "column" ? (
        <div className="chat__actions">
          {topic && (
            <Button size="sm" variant="ghost" onClick={() => store.show({ kind: "topic", topic })}>
              Full chat
            </Button>
          )}
          <Button variant="ghost" label="Close agent" icon={<X size={18} />} onClick={() => store.lookAt(undefined)} />
        </div>
      ) : beside ? (
        <div className="chat__actions">
          {topic && (
            <Button size="sm" variant="ghost" icon={<ArrowUpRight size={14} />} onClick={() => store.show({ kind: "topic", topic })}>
              Open chat
            </Button>
          )}
          {beside.onClose && <Button variant="ghost" label="Hide chat" icon={<ChevronDown size={18} />} onClick={beside.onClose} />}
        </div>
      ) : (
        <div className="chat__actions">
          {info?.declared && startable(info.declared) && (
            <Button size="sm" icon={<Play size={14} />} busy={starting} onClick={() => void store.startDeclared(info.declared!, info.declared!.id, name)}>
              Start
            </Button>
          )}
          {stoppedEntry && can("resume") && !away && (
            <Button size="sm" icon={<Play size={14} />} onClick={() => void store.resumeAgent(stoppedEntry)}>
              Start
            </Button>
          )}
          {topic && !info?.start && (
            <Segmented<ChatMode>
              label="View"
              size="sm"
              value={chatMode}
              onChange={(mode) => store.setChatMode(mode)}
              options={[
                { value: "reply", label: "Reply", title: "Your prompts, final replies, questions and approvals" },
                { value: "normal", label: "Normal" },
                { value: "all", label: "All", title: "Every tool call, expanded" },
              ]}
            />
          )}
          <Button variant="ghost" label="Search in chat" icon={<Search size={17} />} onClick={onToggleFinding} pressed={finding !== null} />
          {topic && inspectorRoom && (
            <Button
              variant="ghost"
              label={inspector ? "Hide details" : "Show details"}
              icon={inspector ? <PanelRightClose size={17} /> : <PanelRightOpen size={17} />}
              pressed={inspector}
              onClick={() => store.toggleInspector()}
            />
          )}
          <span className="chat__more-wrap">
            <Button variant="ghost" label={barBadge ? "More (1 update available)" : "More"} icon={<MoreHorizontal size={17} />} onClick={menu.fromButton} />
            {barBadge && (
              <span className="more-badge" title={updateLabel} aria-hidden>
                1
              </span>
            )}
          </span>
        </div>
      )}
      {menu.at && <Menu items={menuItems} at={menu.at} onClose={menu.close} />}
      {open && info && <AgentInfoWindow topic={topic} info={info} name={name} provider={provider} away={away} under={block} onClose={close} onUsage={onUsage} onChanges={onChanges} onConfirm={onConfirm} />}
    </header>
  );
}
