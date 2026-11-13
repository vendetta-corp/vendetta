// The shell: the chat list, the open screen, and the agent beside it on wide screens.
import { ContextAccent } from "./ui/ContextAccent";
import { ArrowLeft } from "lucide-react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import * as chat from "./kit/chatState";
import { arrange } from "./kit/support";
import { above, foldTeams } from "./kit/teams";
import { store, useApp } from "./model/store";
import { AlertBanner } from "./ui/AlertBanner";
import { Home } from "./ui/Dashboard";
import { Chat } from "./ui/Chat";
import { Button, Empty, cx } from "./ui/common";
import { InspectionDialog, Inspector } from "./ui/Inspector";
import { ManagersDialog } from "./ui/ManagersDialog";
import { Schedules } from "./ui/Schedules";
import { Project } from "./ui/Project";
import { PageViewer } from "./ui/Pages";
import { Pairing, Settings } from "./ui/Settings";
import { People, ProviderItems, Shares } from "./ui/Sharing";
import { Sidebar } from "./ui/Sidebar";
import { Tasks } from "./ui/Tasks";
import { VoicePanel } from "./ui/Voice";
import { MediaViewerHost } from "./ui/MediaViewer";
import { MarkEditorHost } from "./ui/MarkEditor";
import "./ui/markViewer";

/** How wide the window is when the inspector first has room beside a chat. */
export const INSPECTOR_FROM = 1280;

function useWidth(): number {
  const [width, setWidth] = useState(window.innerWidth);
  useEffect(() => {
    const resize = () => setWidth(window.innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  return width;
}

/** The topmost open dialog, kept current as dialogs open, close, and go. */
function useTopDialog(): HTMLDialogElement | null {
  const [top, setTop] = useState<HTMLDialogElement | null>(null);
  useEffect(() => {
    const read = () => {
      const open = document.querySelectorAll<HTMLDialogElement>("dialog[open]");
      setTop(open[open.length - 1] ?? null);
    };
    const watch = new MutationObserver(read);
    watch.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["open"] });
    read();
    return () => watch.disconnect();
  }, []);
  return top;
}

/** Screens only Advanced mode leads to. */
const ADVANCED_ONLY: ReadonlySet<string> = new Set(["overview", "tasks", "schedules", "schedule", "history"]);

/** Simple mode's main area on a desktop, before a chat is picked. */
function PickAChat() {
  return (
    <main className="screen screen--empty" aria-label="Chats">
      <Empty title="Pick a chat">Or start one with New agent.</Empty>
    </main>
  );
}

/** An Advanced screen opened in Simple mode, by a link: it says so, with the switch. */
function AdvancedOnly({ children }: { children: React.ReactNode }) {
  return (
    <div className="advanced-only">
      <p className="advanced-only__note" role="note">
        This is in Advanced mode.
        <Button size="sm" onClick={() => store.setSimple(false)}>
          Switch to Advanced
        </Button>
      </p>
      {children}
    </div>
  );
}

function Toast() {
  const toast = useApp((s) => s.toast);
  // Inside the topmost open dialog, if any: a modal dialog's backdrop covers, and makes inert, all else.
  // When it closes, the toast goes back to the page, so what an action said outlives its dialog.
  const dialog = useTopDialog();
  if (!toast) return null;
  return createPortal(
    <div className={cx("toast", toast.error && "toast--error", toast.warning && "toast--warning")} role={toast.error || toast.warning ? "alert" : "status"} onClick={() => store.dismissToast()}>
      {toast.text}
    </div>,
    dialog ?? document.body,
  );
}

/** Chats in the list's order, members beneath their managers unless their team is folded, for stepping with the keyboard. */
function orderedTopics(): string[] {
  const tree = arrange(chat.tree(store.view, "", store.showExited), store.pins);
  return [...(tree.master ? [tree.master.id] : []), ...tree.sections.flatMap((s) => (store.collapsedProjects.includes(s.title) ? [] : foldTeams(s.rows, store.foldedTeams).rows.map((r) => r.topic.id)))];
}

export function App() {
  const loaded = useApp((s) => s.loaded);
  const paired = useApp((s) => s.hasCredentials);
  const route = useApp((s) => s.route);
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : null));
  const inspection = useApp((s) => s.inspection);
  const editingManagers = useApp((s) => s.editingManagers);
  const linkedPage = useApp((s) => s.linkedPage);
  const width = useWidth();
  const simple = useApp((s) => s.simple);
  // Simple mode has no inspector beside a chat; from 1280 pixels there is room, and it shows unless hidden.
  const inspectorOpen = useApp((s) => s.inspectorOpen);
  const inspectorRoom = !simple && width >= INSPECTOR_FROM && route.kind === "topic";
  const inspector = inspectorRoom && inspectorOpen;
  const narrow = width < 900;

  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.altKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
        event.preventDefault();
        const list = orderedTopics();
        const open = store.route.kind === "topic" ? store.route.topic ?? "" : "";
        // A member of a folded team steps from the nearest of its managers shown.
        const at = list.indexOf(open);
        const shown = above(store.view, open).find((id) => list.includes(id));
        const current = at >= 0 ? at : shown ? list.indexOf(shown) : -1;
        const next = list[(current + (event.key === "ArrowDown" ? 1 : -1) + list.length) % list.length];
        if (next) store.show({ kind: "topic", topic: next });
      }
      if (event.altKey && event.key.toLowerCase() === "m" && !event.ctrlKey && !event.metaKey) {
        event.preventDefault();
        if (store.voiceMode) store.endVoiceMode();
        else store.startVoiceMode(store.masterTopic);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  if (!loaded) return <div className="boot" aria-busy="true" />;
  if (!paired) return <Pairing />;

  let screen;
  switch (route.kind) {
    case "topic":
      screen = <Chat key={route.topic ?? "root"} topic={route.topic} inspector={inspector} inspectorRoom={inspectorRoom} />;
      break;
    case "project":
      screen = <Project key={route.project} project={route.project} />;
      break;
    case "tasks":
      screen = <Tasks key={route.project} project={route.project} open={route.task} />;
      break;
    case "schedules":
      screen = <Schedules key={route.project} project={route.project} />;
      break;
    case "schedule":
      screen = <Schedules key={route.project} selected={route.id} project={route.project} />;
      break;
    case "settings":
      screen = <Settings key={route.section ?? ""} section={route.section} />;
      break;
    case "people":
      screen = <People />;
      break;
    case "sharing":
      screen = <Shares />;
      break;
    case "items":
      screen = <ProviderItems key={`${route.provider}/${route.owner}`} provider={route.provider} owner={route.owner} />;
      break;
    default:
      // Simple mode has no overview: the desktop's main area waits for a chat.
      screen = simple && route.kind === "home" && !narrow ? <PickAChat /> : <Home narrow={narrow} />;
  }
  // A screen of Advanced mode, reached by a link in Simple: shown, with a way to switch.
  if (simple && ADVANCED_ONLY.has(route.kind)) screen = <AdvancedOnly>{screen}</AdvancedOnly>;
  const showingVoiceChat = voiceTopic !== null && route.kind === "topic";
  const inspectionHere = inspector && inspection?.topic === (route.kind === "topic" ? route.topic : undefined);
  return (
    <div className={cx("shell", inspector && "has-inspector", narrow && "is-narrow", route.kind === "home" && "at-home")}>
      <Sidebar />
      <ContextAccent />
      <div className="shell__main">
        {narrow && route.kind !== "home" && (
          <a className="back-link" href="#/">
            <ArrowLeft size={16} aria-hidden /> <span className="back-link__label">Chats</span>
          </a>
        )}
        {screen}
        {voiceTopic !== null && !showingVoiceChat && (
          <div className="voice-dock">
            <VoicePanel showsChat floating />
          </div>
        )}
      </div>
      {inspector && <Inspector topic={route.kind === "topic" ? route.topic : undefined} />}
      {inspection && !inspectionHere && <InspectionDialog />}
      {editingManagers && <ManagersDialog topic={editingManagers} onClose={() => store.editManagers()} />}
      {linkedPage && (
        <PageViewer
          key={linkedPage.blob}
          page={{ id: linkedPage.blob, fileName: `${linkedPage.name}.html` }}
          topic={linkedPage.topic}
          title={linkedPage.title}
          onClose={() => store.closeLinkedPage()}
        />
      )}
      <Toast />
      <MediaViewerHost />
      <AlertBanner />
      <MarkEditorHost />
    </div>
  );
}
