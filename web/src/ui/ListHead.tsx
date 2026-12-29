// The top of the chat list: its name, which opens the ways to show it and what is done to all of it, then
// Mark all as read while something is unread, Search, and New agent.
import { ArrowLeft, Bell, CheckCheck, ChevronDown, Folder, History, Inbox, Search, SquareCheck, SquarePen } from "lucide-react";
import type { ReactNode } from "react";
import type { BindingId } from "../kit/keymap";
import { Menu, cx, separator, useMenu } from "./common";
import { ActionHint, Hinted, useActionKey } from "./shortcuts";
import { usePhone } from "./viewport";

/** How the chat list groups: by what it needs from the owner, or by project. */
export type ListBy = "state" | "project";

function HeadButton({ action, label, children, onClick }: { action: BindingId; label: string; children: ReactNode; onClick: () => void }) {
  const key = useActionKey(action);
  return (
    <Hinted action={action}>
      <button type="button" className="icon-button" aria-label={label} title={key ? `${label} (${key})` : label} onClick={onClick}>
        {children}
      </button>
    </Hinted>
  );
}

export function ListHead({ history, by, unread, noticesMark, noticesCurrent, onBy, onChats, onHistory, onSelect, onMarkAll, onNotices, onSearch, onNewAgent }: {
  /** It shows History, not the chats. */
  history: boolean;
  by: ListBy;
  /** Chats with something unread. */
  unread: number;
  /** Whether Notices has something unread or waiting for a decision. */
  noticesMark?: boolean;
  /** Whether Notices is the open screen. */
  noticesCurrent?: boolean;
  onBy: (by: ListBy) => void;
  onChats: () => void;
  onHistory: () => void;
  onSelect: () => void;
  onMarkAll: () => void;
  onNotices: () => void;
  onSearch: () => void;
  onNewAgent: () => void;
}) {
  const phone = usePhone();
  const menu = useMenu();
  const flip = useActionKey("toggleListBy");
  const historyKey = useActionKey("history");
  const selectKey = useActionKey("selectAgents");
  const markKey = useActionKey("markAllRead");
  const Heading = phone ? "h1" : "h2";
  const size = phone ? 20 : 16;
  if (history)
    return (
      <header className="list-head">
        <HeadButton action="chats" label="Back to chats" onClick={onChats}>
          <ArrowLeft size={size} aria-hidden />
        </HeadButton>
        <Heading className="list-head__title">History</Heading>
      </header>
    );
  return (
    <header className="list-head">
      <Heading className="list-head__title" data-action="toggleListBy">
        <button type="button" className="list-head__menu" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.fromButton}>
          {by === "state" ? "Inbox" : "Projects"}
          <ChevronDown size={phone ? 18 : 14} aria-hidden />
        </button>
        <ActionHint action="toggleListBy" className="key-hint--caption" />
      </Heading>
      <span className="list-head__actions">
        {unread > 0 && (
          <HeadButton action="markAllRead" label="Mark all as read" onClick={onMarkAll}>
            <CheckCheck size={size} aria-hidden />
          </HeadButton>
        )}
        <button
          type="button"
          className={cx("icon-button list-head__bell", noticesCurrent && "is-current")}
          aria-label={noticesMark ? "Notices, unread" : "Notices"}
          aria-current={noticesCurrent ? "page" : undefined}
          title="Notices"
          onClick={onNotices}
        >
          <Bell size={size} aria-hidden />
          {noticesMark && <span className="list-head__dot" aria-hidden />}
        </button>
        <HeadButton action="searchChats" label="Search chats" onClick={onSearch}>
          <Search size={size} aria-hidden />
        </HeadButton>
        <HeadButton action="newAgent" label="New agent" onClick={onNewAgent}>
          <SquarePen size={size} aria-hidden />
        </HeadButton>
      </span>
      {menu.at && (
        <Menu
          at={menu.at}
          onClose={menu.close}
          items={[
            { label: "By state", icon: <Inbox size={15} />, selected: by === "state", hint: by === "state" ? undefined : flip, onSelect: () => onBy("state") },
            { label: "By project", icon: <Folder size={15} />, selected: by === "project", hint: by === "project" ? undefined : flip, onSelect: () => onBy("project") },
            separator,
            { label: "History", icon: <History size={15} />, hint: historyKey, onSelect: onHistory },
            { label: "Select agents", icon: <SquareCheck size={15} />, hint: selectKey, onSelect: onSelect },
            { label: "Mark all as read", icon: <CheckCheck size={15} />, hint: markKey, disabled: !unread, onSelect: onMarkAll },
          ]}
        />
      )}
    </header>
  );
}
