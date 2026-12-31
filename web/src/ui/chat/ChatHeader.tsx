// A chat's title bar. At its left the agent's state, name and where it runs: one button, which opens the chat's
// menu, its whole name first. At its right how much of the chat shows, search and the side panel.
import { ArrowUpRight, ChevronDown, PanelRightClose, PanelRightOpen, Play, Search, TriangleAlert, X } from "lucide-react";
import { type RefObject, useCallback, useRef } from "react";
import { type Topic, startable } from "../../kit/models";
import { type ChatAction as ShareAction, groupTitle } from "../../kit/sharing";
import { type HistoryEntry } from "../../kit/support";
import { type ChatMode, store, useApp } from "../../model/store";
import { Button, ChatMarks, ChatPicture, Menu, type MenuItem, PlaceLine, Segmented, Spinner, type useMenu, failedStart, marksSay, usePinned, usePlace, useShown, TopicGlyph, cx } from "../common";
import { usePhone } from "../viewport";

export function ChatHeader({
  topic,
  info,
  name,
  provider,
  names,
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
  block,
  onMenu,
  menu,
  menuItems,
  barBadge,
  updateLabel,
}: {
  topic?: string;
  info?: Topic;
  name: string;
  provider?: string;
  /** A group's agents, in place of where one runs. */
  names?: string;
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
  /** The title, under which its menu opens. */
  block: RefObject<HTMLDivElement | null>;
  /** Opens the menu under the title, or closes it. */
  onMenu: () => void;
  menu: ReturnType<typeof useMenu>;
  menuItems: MenuItem[];
  barBadge: boolean;
  updateLabel?: string;
}) {
  const place = usePlace(info);
  const pinned = usePinned(info?.id);
  const phone = usePhone();
  const { state, dimmed } = useShown(info);
  const title = useRef<HTMLButtonElement>(null);
  // Closed from within, as by Escape or a choice, the title has the focus again.
  const { close } = menu;
  const closed = useCallback(() => {
    if (document.activeElement?.closest(".menu-layer")) title.current?.focus({ preventScroll: true });
    close();
  }, [close]);
  const project = useApp((s) => (info?.group && s.state.groups[info.group] ? groupTitle(s.state.groups[info.group]) : undefined));
  // What is known of what it is for: its project, and whom it works for.
  const line = [project, place.find((part) => part.kind === "manager")?.text].filter(Boolean).join(" · ");

  const failed = failedStart(info);

  return (
    <header className="chat__head">
      <div className={cx("chat__title", dimmed && "is-dimmed")} ref={block}>
        {info && <span className="chat__glyph"><TopicGlyph topic={info} state={state} /></span>}
        <div className="chat__lines">
          <div className="chat__name">
            {info && <ChatPicture avatar={info.avatar} />}
            <h1>
              {/* The button's own area is the whole block, its state, marks and place included, so its tooltip says the whole name and what the marks mean. */}
              <button ref={title} type="button" dir="auto" className="chat__about" aria-haspopup="menu" aria-expanded={menu.open} title={[name, ...(info ? marksSay(info, pinned) : []), ...(barBadge && updateLabel ? [updateLabel] : [])].join("\n")} onPointerEnter={() => void (store.launchOptions || store.refreshLaunchOptions())} onClick={onMenu}>
                {name}
                {barBadge && <span className="visually-hidden">, 1 update available</span>}
              </button>
            </h1>
            {info && <ChatMarks topic={info} untitled only={phone ? "muted" : undefined} />}
            {failed ? (
              <TriangleAlert size={14} className="chat__busy tone-alarm-text" aria-label={failed} />
            ) : (
              busy && <Spinner size={13} label={busy} className="chat__busy" />
            )}
            <span className="chat__arrow" aria-hidden>
              <ChevronDown size={14} />
              {barBadge && <span className="more-badge">1</span>}
            </span>
          </div>
          {info ? (
            <span className="place-marks">
              {names ? <span className="place chat__place">{names}</span> : <PlaceLine parts={place} provider={provider} className="chat__place" />}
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
        </div>
      )}
      {menu.at && <Menu items={menuItems} at={menu.at} onClose={closed} head={{ name, line: line || undefined }} opener={block} />}
    </header>
  );
}
