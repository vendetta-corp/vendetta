// The shell: the chat list, the open screen, and the agent beside it on wide screens.
import { ArrowLeft } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import * as chat from "./kit/chatState";
import { needsAttention, stateLabel, topicTitle } from "./kit/models";
import { store, useApp } from "./model/store";
import { Chat } from "./ui/Chat";
import { Avatar, Empty, Kbd, cx, mod } from "./ui/common";
import { InspectionDialog, Inspector } from "./ui/Inspector";
import { Schedules } from "./ui/Schedules";
import { Project } from "./ui/Project";
import { Pairing, Settings } from "./ui/Settings";
import { Sidebar } from "./ui/Sidebar";
import { Tasks } from "./ui/Tasks";
import { VoicePanel } from "./ui/Voice";

function useWidth(): number {
  const [width, setWidth] = useState(window.innerWidth);
  useEffect(() => {
    const resize = () => setWidth(window.innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  return width;
}

function Toast() {
  const toast = useApp((s) => s.toast);
  if (!toast) return null;
  return (
    <div className={cx("toast", toast.error && "toast--error")} role={toast.error ? "alert" : "status"} onClick={() => store.dismissToast()}>
      {toast.text}
    </div>
  );
}

/** With nothing open: who needs you, and what is running. */
function Home() {
  const state = useApp((s) => s.state);
  const tree = useMemo(() => chat.tree(state), [state]);
  const topics = tree.sections.flatMap((s) => s.topics.map((t) => ({ topic: t, title: topicTitle(t, s.title), project: s.title })));
  const attention = topics.filter((t) => needsAttention(t.topic.state));
  const running = topics.filter((t) => t.topic.state === "running");
  return (
    <main className="screen home" aria-label="Overview">
      <div className="screen__body">
        <div className="home__inner">
          <h1>{attention.length ? "waiting on you" : running.length ? "agents at work" : "all quiet"}</h1>
          {[...attention, ...running].length > 0 ? (
            <ul className="home__list">
              {[...attention, ...running].map(({ topic, title, project }) => (
                <li key={topic.id}>
                  <a href={`#/topic/${encodeURIComponent(topic.id)}`} className="home__item">
                    <Avatar name={title} state={topic.state} size={36} />
                    <span className="home__text">
                      <strong>{title}</strong>
                      <span className="muted small">{project}</span>
                    </span>
                    <span className={cx("chip", topic.state === "approval" ? "chip--alarm" : topic.state === "question" ? "chip--ask" : "chip--live")}>{stateLabel[topic.state]}</span>
                  </a>
                </li>
              ))}
            </ul>
          ) : (
            <Empty title="Nothing needs you">Pick a chat on the left, or start a new agent.</Empty>
          )}
          <dl className="facts shortcuts home__keys">
            <div>
              <dt>Search</dt>
              <dd>
                <Kbd>{mod} K</Kbd>
              </dd>
            </div>
            <div>
              <dt>Next chat</dt>
              <dd>
                <Kbd>Alt ↓</Kbd>
              </dd>
            </div>
            <div>
              <dt>Talk to Master</dt>
              <dd>
                <Kbd>Alt M</Kbd>
              </dd>
            </div>
          </dl>
        </div>
      </div>
    </main>
  );
}

/** Chats in the list's order, for stepping with the keyboard. */
function orderedTopics(): string[] {
  const tree = chat.tree(store.state, "", store.showExited);
  return [...(tree.master ? [tree.master.id] : []), ...tree.sections.flatMap((s) => (store.collapsedProjects.includes(s.title) ? [] : s.topics.map((t) => t.id)))];
}

export function App() {
  const loaded = useApp((s) => s.loaded);
  const paired = useApp((s) => s.hasCredentials);
  const route = useApp((s) => s.route);
  const voiceTopic = useApp((s) => (s.voiceMode ? s.voiceMode.topic ?? "" : null));
  const inspection = useApp((s) => s.inspection);
  const width = useWidth();
  const inspector = width >= 1500 && route.kind === "topic";
  const narrow = width < 900;

  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.altKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
        event.preventDefault();
        const list = orderedTopics();
        const current = store.route.kind === "topic" ? list.indexOf(store.route.topic ?? "") : -1;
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
      screen = <Chat key={route.topic ?? "root"} topic={route.topic} inspector={inspector} />;
      break;
    case "project":
      screen = <Project key={route.project} project={route.project} />;
      break;
    case "tasks":
      screen = <Tasks key={route.project} project={route.project} />;
      break;
    case "schedules":
      screen = <Schedules key={route.project} project={route.project} />;
      break;
    case "schedule":
      screen = <Schedules key={route.project} selected={route.id} project={route.project} />;
      break;
    case "settings":
      screen = <Settings />;
      break;
    default:
      screen = <Home />;
  }
  const showingVoiceChat = voiceTopic !== null && route.kind === "topic";
  const inspectionHere = inspector && inspection?.topic === (route.kind === "topic" ? route.topic : undefined);
  return (
    <div className={cx("shell", inspector && "has-inspector", narrow && "is-narrow", route.kind === "home" && "at-home")}>
      <Sidebar />
      <div className="shell__main">
        {narrow && route.kind !== "home" && (
          <a className="back-link" href="#/">
            <ArrowLeft size={16} aria-hidden /> Chats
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
      <Toast />
    </div>
  );
}
