// The shell: the rail of screens and the chat list on the app's ground, then one panel with the open screen and,
// on wide windows, the agent beside its chat.
import { ContextAccent } from "./ui/ContextAccent";
import { ArrowLeft } from "lucide-react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { pageKey } from "./model/slices/ui";
import { routePath, store, useApp } from "./model/store";
import { AlertBanner } from "./ui/AlertBanner";
import { PluginScreen } from "./ui/plugin/PluginPage";
import { pageAbove, useCameFrom } from "./ui/plugin/page/context";
import { Chat } from "./ui/Chat";
import { Home } from "./ui/Home";
import { Notices } from "./ui/Notices";
import { cx } from "./ui/common";
import { InspectionDialog, Inspector } from "./ui/Inspector";
import { ManagersDialog } from "./ui/ManagersDialog";
import { Schedules } from "./ui/Schedules";
import { Project } from "./ui/Project";
import { PageViewer } from "./ui/Pages";
import { LogChat } from "./ui/LogChat";
import { logKey } from "./kit/log";
import { PageScreen } from "./ui/PageScreen";
import { Pairing, Settings } from "./ui/Settings";
import { Rail } from "./ui/Rail";
import { LinkDialog, ServersDialog } from "./ui/Servers";
import { Sidebar } from "./ui/Sidebar";
import { Tasks } from "./ui/Tasks";
import { VoicePanel } from "./ui/Voice";
import { CommandScreen } from "./ui/Command";
import { MediaViewerHost } from "./ui/MediaViewer";
import { MarkEditorHost } from "./ui/MarkEditor";
import { KeyboardHost, useShortcut } from "./ui/shortcuts";
import { Recover } from "./ui/Recover";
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

export function App() {
  const loaded = useApp((s) => s.loaded);
  const paired = useApp((s) => s.hasCredentials);
  const route = useApp((s) => s.route);
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : s.voiceCall ? s.voiceCallTopic ?? "" : null));
  const inspection = useApp((s) => s.inspection);
  const editingManagers = useApp((s) => s.editingManagers);
  const linkedPage = useApp((s) => s.linkedPage);
  const width = useWidth();
  // From 1280 pixels there is room for the inspector beside a chat, and it shows unless hidden.
  const inspectorOpen = useApp((s) => s.inspectorOpen);
  // A group has no agent of its own to inspect.
  const inGroup = useApp((s) => s.route.kind === "topic" && !!s.route.topic && !!s.state.topics[s.route.topic]?.groupChat);
  const inspectorRoom = width >= INSPECTOR_FROM && route.kind === "topic" && !inGroup;
  const inspector = inspectorRoom && inspectorOpen;
  const narrow = width < 900;
  const link = useApp((s) => s.link.kind);
  const choosing = useApp((s) => s.choosing);
  // Until a page comes with its title: its own in the menus, else what its plugin's page is called there.
  const pageLabel = useApp((s) => {
    if (route.kind !== "plugin") return undefined;
    const pages = s.uiContributions().filter((c) => c.plugin === route.plugin && "page" in c.on);
    return (pages.find((c) => "page" in c.on && c.on.page === route.page) ?? pages[0])?.label;
  });

  // A plugin's page or one in the viewer goes back to where it was opened from; one opened by its address, to the page its own way back names.
  const from = useCameFrom();
  const above = useApp((s) => (route.kind === "plugin" ? pageAbove(s.uiPages.get(pageKey(route.plugin, route.page))?.data) : undefined));
  const back = (() => {
    if (from) return { href: from.href, label: from.title ?? "Back" };
    if (route.kind === "plugin" && above) return { href: `#/${routePath({ ...route, page: above })}`, label: "Back" };
    if (route.kind === "schedule") return { href: `#/${routePath({ kind: "schedules", project: route.project })}`, label: "Schedules" };
    return { href: "#/", label: "Chats" };
  })();
  // Back, from the keyboard: the screen's own back button, then where the back link goes.
  useShortcut("back", () => {
    const seen = (el: Element | null) => !!el && el.getClientRects().length > 0;
    const own = [...document.querySelectorAll<HTMLElement>(".shell__main :is(.page-back, [data-back])")].find(seen);
    if (own) return void own.click();
    if (route.kind === "home") return false;
    if (from) store.goBack();
    else location.hash = back.href;
  });
  if (!loaded) return <div className="boot" aria-busy="true" />;
  if (!paired) return <Pairing />;
  const servers = (
    <>
      {choosing && <ServersDialog />}
      <LinkDialog />
    </>
  );

  let screen;
  switch (route.kind) {
    case "topic":
      screen = <Chat key={route.topic ?? "root"} topic={route.topic} inspector={inspector} inspectorRoom={inspectorRoom} />;
      break;
    case "notices":
      screen = <Notices focus={route.focus} />;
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
    case "page_view":
      screen = <PageScreen key={`${route.preview ? "preview" : "view"}/${route.page}/${route.topic ?? ""}`} name={route.page} preview={route.preview} chatHint={route.topic} narrow={narrow} />;
      break;
    case "plugin":
      screen = <PluginScreen key={`${route.plugin}/${route.page}`} plugin={route.plugin} page={route.page} section={route.section} narrow={narrow} label={pageLabel ?? "Page"} />;
      break;
    case "log":
      screen = <LogChat key={logKey(route.worker, route.chat)} worker={route.worker} chat={route.chat} />;
      break;
    case "overview":
      screen = <Home />;
      break;
    default:
      // A phone's home is the chat list; a desktop's, a plugin's home page, else it waits for a chat.
      screen = narrow ? null : <Home />;
  }
  const showingVoiceChat = voiceTopic !== null && route.kind === "topic";
  const inspectionHere = inspector && inspection?.topic === (route.kind === "topic" ? route.topic : undefined);
  // Command mode is its own screen over the whole app, as a call is.
  if (route.kind === "command")
    return (
      <>
        <CommandScreen narrow={narrow} />
        {inspection && <InspectionDialog />}
        {linkedPage && <PageViewer key={linkedPage.blob} page={{ id: linkedPage.blob, fileName: `${linkedPage.name}.html` }} topic={linkedPage.topic} title={linkedPage.title} note={linkedPage.note} onClose={() => store.closeLinkedPage()} />}
        <Toast />
        <MediaViewerHost />
        <AlertBanner />
        <MarkEditorHost />
        <KeyboardHost />
        {servers}
      </>
    );
  return (
    <div className={cx("shell", inspector && "has-inspector", narrow && "is-narrow", route.kind === "home" && "at-home")} data-link={link}>
      <Rail />
      <Recover part="sidebar">
        <Sidebar />
      </Recover>
      <ContextAccent />
      <div className="shell__panel">
        <div className="shell__main">
          {narrow && route.kind !== "home" && (
            <a
              className="back-link"
              href={back.href}
              onClick={(event) => {
                if (!from || event.metaKey || event.ctrlKey || event.shiftKey) return;
                event.preventDefault();
                store.goBack();
              }}
            >
              <ArrowLeft size={16} aria-hidden /> <span className="back-link__label">{back.label}</span>
            </a>
          )}
          <Recover part="screen">{screen}</Recover>
          {voiceTopic !== null && !showingVoiceChat && (
            <div className="voice-dock">
              <VoicePanel showsChat floating />
            </div>
          )}
        </div>
        {inspector && (
          <Recover part="inspector">
            <Inspector topic={route.kind === "topic" ? route.topic : undefined} />
          </Recover>
        )}
      </div>
      {inspection && !inspectionHere && <InspectionDialog />}
      {editingManagers && <ManagersDialog topic={editingManagers} onClose={() => store.editManagers()} />}
      {linkedPage && (
        <PageViewer
          key={linkedPage.blob}
          page={{ id: linkedPage.blob, fileName: `${linkedPage.name}.html` }}
          topic={linkedPage.topic}
          title={linkedPage.title}
          note={linkedPage.note}
          onClose={() => store.closeLinkedPage()}
        />
      )}
      <Toast />
      <MediaViewerHost />
      <AlertBanner />
      <MarkEditorHost />
      <KeyboardHost />
      {servers}
    </div>
  );
}
