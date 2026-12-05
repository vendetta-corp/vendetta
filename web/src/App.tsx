// The shell: the chat list, the open screen, and the agent beside it on wide screens.
import { ContextAccent } from "./ui/ContextAccent";
import { ArrowLeft } from "lucide-react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { store, useApp } from "./model/store";
import { AlertBanner } from "./ui/AlertBanner";
import { PluginScreen, cameFromPage } from "./ui/plugin/PluginPage";
import { useHome } from "./ui/plugin/slots";
import { Chat } from "./ui/Chat";
import { Button, Empty, cx } from "./ui/common";
import { InspectionDialog, Inspector } from "./ui/Inspector";
import { ManagersDialog } from "./ui/ManagersDialog";
import { Schedules } from "./ui/Schedules";
import { Project } from "./ui/Project";
import { PageViewer } from "./ui/Pages";
import { PageScreen } from "./ui/PageScreen";
import { PinScreen } from "./ui/HomePins";
import { Pairing, Settings } from "./ui/Settings";
import { PeopleScreen } from "./ui/People";
import { HostsScreen } from "./ui/Hosts";
import { ProviderItems } from "./ui/Connections";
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

/** Screens only Advanced mode leads to. */
const ADVANCED_ONLY: ReadonlySet<string> = new Set(["tasks", "schedules", "schedule", "history"]);

/** Whether a plugin page is reached only from Advanced mode: every `nav` contribution opening it is Advanced's. */
function useAdvancedPage(plugin: string, page: string): boolean {
  return useApp((s) => {
    const opening = s.uiContributions().filter((c) => c.slot === "nav" && c.plugin === plugin && "page" in c.on && c.on.page === page);
    return opening.length > 0 && opening.every((c) => c.modes && !c.modes.includes("simple"));
  });
}

/** The desktop's main area before a chat is picked, without a plugin's home page. */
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

export function App() {
  const loaded = useApp((s) => s.loaded);
  const paired = useApp((s) => s.hasCredentials);
  const route = useApp((s) => s.route);
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : s.voiceCall ? s.voiceCallTopic ?? "" : null));
  const inspection = useApp((s) => s.inspection);
  const editingManagers = useApp((s) => s.editingManagers);
  const linkedPage = useApp((s) => s.linkedPage);
  const pinView = useApp((s) => s.pinView);
  const width = useWidth();
  const simple = useApp((s) => s.simple);
  // Simple mode has no inspector beside a chat; from 1280 pixels there is room, and it shows unless hidden.
  const inspectorOpen = useApp((s) => s.inspectorOpen);
  const inspectorRoom = !simple && width >= INSPECTOR_FROM && route.kind === "topic";
  const inspector = inspectorRoom && inspectorOpen;
  const narrow = width < 900;
  const home = useHome();
  const advancedPage = useAdvancedPage(route.kind === "plugin" ? route.plugin : "", route.kind === "plugin" ? route.page : "");
  const pageLabel = useApp((s) => (route.kind === "plugin" ? s.uiContributions().find((c) => c.plugin === route.plugin && "page" in c.on && c.on.page === route.page)?.label : undefined));

  // A `settings` page goes back to Settings.
  const peopleBack = useApp((s) => (route.kind === "people" && route.owner ? s.overview?.people.find((p) => p.name === route.owner)?.display_name : undefined));
  // The admin's Secrets page opens from Sharing, as on iOS.
  const backToSharing = useApp((s) => !!s.state.admin && route.kind === "plugin" && route.plugin === "vendetta" && route.page === "secrets");
  // A page in the viewer goes back to where it was opened from.
  const pageViewFrom = useApp((s) => (route.kind === "page_view" ? s.pageViewFrom : undefined));
  const backToSettings = useApp((s) => route.kind === "plugin" && s.uiContributions().some((c) => c.slot === "settings" && c.plugin === route.plugin && "page" in c.on && c.on.page === route.page));
  // A page opened from a Settings page (a tool picker from the MCP gateway) reads in Settings' column too.
  const inSettings = useApp((s) => {
    if (route.kind !== "plugin") return false;
    const settingsPage = (page: string) => s.uiContributions().some((c) => c.slot === "settings" && c.plugin === route.plugin && "page" in c.on && c.on.page === page);
    let page: string | undefined = route.page;
    for (let hops = 0; page && hops < 4; hops++) {
      if (settingsPage(page)) return true;
      page = cameFromPage(route.plugin, page);
    }
    return false;
  });

  // A person's or project's screen goes back to People, a person's project to its person.
  const back =
    route.kind === "people" && route.owner
      ? { href: `#/people/${encodeURIComponent(route.owner)}`, label: peopleBack ?? "Back" }
      : route.kind === "people" && (route.person || route.project)
        ? { href: "#/people", label: "Sharing" }
        : backToSharing
          ? { href: "#/people", label: "Sharing" }
        : route.kind === "hosts"
          ? route.host
            ? { href: "#/hosts", label: "Hosts" }
            : { href: "#/settings", label: "Settings" }
        : backToSettings
          ? { href: "#/settings", label: "Settings" }
          : route.kind === "page_view" && pageViewFrom
            ? { href: pageViewFrom, label: "Back" }
            : { href: "#/", label: "Chats" };
  // Back, from the keyboard: the screen's own back button, then the list's project, then where the back link goes.
  useShortcut("back", () => {
    const seen = (el: Element | null) => !!el && el.getClientRects().length > 0;
    const own = [...document.querySelectorAll<HTMLElement>(".shell__main :is(.page-back, [data-back])")].find(seen);
    if (own) return void own.click();
    const project = document.querySelector<HTMLElement>(".sidebar .project__back");
    if (seen(project)) return void project!.click();
    if (route.kind === "home") return false;
    location.hash = back.href;
  });
  if (!loaded) return <div className="boot" aria-busy="true" />;
  if (!paired) return <Pairing />;
  // A Home Screen pin: its page full screen, without the app around it.
  if (pinView)
    return (
      <>
        <Recover part="screen">
          <PinScreen key={pinView} name={pinView} />
        </Recover>
        <Toast />
      </>
    );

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
    case "hosts":
      screen = <HostsScreen worker={route.worker} host={route.host} />;
      break;
    case "people":
      screen = <PeopleScreen view={route.project ? { project: route.project, owner: route.owner } : { person: route.person }} />;
      break;
    case "items":
      screen = <ProviderItems key={`${route.plugin}/${route.page}`} plugin={route.plugin} page={route.page} />;
      break;
    case "page_view":
      screen = <PageScreen key={`${route.preview ? "preview" : "view"}/${route.page}`} name={route.page} preview={route.preview} chatHint={route.topic} narrow={narrow} />;
      break;
    case "plugin":
      screen = <PluginScreen key={`${route.plugin}/${route.page}`} plugin={route.plugin} page={route.page} narrow={narrow} label={pageLabel ?? route.page} settings={inSettings} />;
      break;
    default:
      // A phone's home is the chat list; a desktop's, a plugin's home page, else it waits for a chat.
      screen = narrow ? null : home ? <PluginScreen key={`${home.plugin}/${home.on.page}`} plugin={home.plugin} page={home.on.page} narrow={narrow} label={home.label} /> : <PickAChat />;
  }
  // A screen of Advanced mode, reached by a link in Simple: shown, with a way to switch.
  if (simple && (ADVANCED_ONLY.has(route.kind) || (route.kind === "plugin" && advancedPage))) screen = <AdvancedOnly>{screen}</AdvancedOnly>;
  const showingVoiceChat = voiceTopic !== null && route.kind === "topic";
  const inspectionHere = inspector && inspection?.topic === (route.kind === "topic" ? route.topic : undefined);
  // Command mode is its own screen over the whole app, as a call is.
  if (route.kind === "command")
    return (
      <>
        <CommandScreen narrow={narrow} />
        {inspection && <InspectionDialog />}
        {linkedPage && <PageViewer key={linkedPage.blob} page={{ id: linkedPage.blob, fileName: `${linkedPage.name}.html` }} topic={linkedPage.topic} title={linkedPage.title} onClose={() => store.closeLinkedPage()} />}
        <Toast />
        <MediaViewerHost />
        <AlertBanner />
        <MarkEditorHost />
        <KeyboardHost />
      </>
    );
  return (
    <div className={cx("shell", inspector && "has-inspector", narrow && "is-narrow", route.kind === "home" && "at-home")}>
      <Recover part="sidebar">
        <Sidebar />
      </Recover>
      <ContextAccent />
      <div className="shell__main">
        {narrow && route.kind !== "home" && (
          <a className="back-link" href={back.href}>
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
      <KeyboardHost />
    </div>
  );
}
