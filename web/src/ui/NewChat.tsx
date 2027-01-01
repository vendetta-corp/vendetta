// New agent: the message box with, under its text, where the agent starts and what it runs on as one row of
// quiet choices. Start starts an agent with the text as its first message; To Master sends it to the Master's
// chat instead. With groups on, it makes one too (`NewGroup`).
import { Camera, ChevronDown, Crown, ImagePlus, Mic, Paperclip, Plus, Search, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { readPaste } from "../kit/clipboard";
import { type LaunchProject, defaultProject, idleWords, launchKey, launchProjects, launchTitle, rankProjects, sharedProjects } from "../kit/launch";
import { agentToast } from "../kit/agentToasts";
import { NEW_AGENT_WORDS, type ProjectRow } from "../kit/newAgent";
import { withDraft } from "../kit/forward";
import { duration } from "../kit/media";
import { Recorder, type VoiceNote } from "../model/recorder";
import { readHere, refusedKept, writeHere } from "../model/storage";
import { unfinished } from "../model/unfinished";
import { type Outgoing, store, useApp } from "../model/store";
import { pageCovered } from "../model/store/types";
import { Button, Menu, Spinner, Switch, useMenu } from "./common";
import { AttachmentTray, RecordingBar, VoiceButton, attachAll, prepareFiles } from "./Composer";
import { PhotoEditor } from "./PhotoEditor";
import { FormatBar, RichField, type RichFieldHandle } from "./RichField";
import { PlacePicker } from "./Places";
import { NewGroup } from "./NewGroup";
import { type NewAgentPicks, useChosenProject, useNewAgent, useProjectRows } from "./newAgentForm";
import { ChoicePicker, ReadingChoices } from "./TeamChoices";
import { HostPick, LoginMenu, MenuButton, ProjectOption, ProjectSquare, ProviderMenu, RunName, HeadlessPick } from "./picks";
import { finePointer } from "./viewport";

const DRAFT = "newChatDraft";
/** The project list's tallest, and its distance from its button and the window's edge. */
const PANEL = 420;
const GAP = 8;

/** What a form held that closed while it started and was refused. */
interface Held {
  text: string;
  attachments: Outgoing[];
  note?: VoiceNote;
  kind: "agent" | "manager" | "group";
  ephemeral: boolean;
  /** Where it was opened, and what it was to start. */
  opened: string;
  project: LaunchProject;
  picks: NewAgentPicks;
  /** The manager whose team it joins. */
  inTeam?: string;
}
/** Those, the oldest first: each next form opens with one. */
let refusedForms: Held[] = [];
void refusedKept.load<Held>().then((kept) => (refusedForms = [...kept, ...refusedForms]));
const setRefused = (forms: Held[]) => {
  refusedForms = forms;
  refusedKept.save(forms);
};

/** A form's opening text: a refused one's, then what else was left typed. */
const leftTyped = (back?: Held) => {
  const kept = readHere(DRAFT, "");
  return !back?.text || back.text === kept ? kept : [back.text, kept].filter((words) => words.trim()).join("\n");
};

/**
 * `draft`, from a page's New agent, leads the first message, before what was
 * left typed here; `project` is picked when it is one of the list's.
 */
export function NewChat({ project: from, draft, inTeam: joins, onClose }: { project?: string; draft?: string; inTeam?: string; onClose: () => void }) {
  const listed = useApp((s) => s.projects);
  const groups = useApp((s) => s.state.groups);
  const shared = useMemo(() => sharedProjects(groups), [groups]);
  const projects = useMemo(() => (listed || shared.length ? launchProjects(listed ?? [], shared) : undefined), [listed, shared]);
  const options = useApp((s) => s.launchOptions);
  const online = useApp((s) => s.link.kind === "online");
  const voiceOn = useApp((s) => s.state.transcription);
  // The Master's chat as the list shows it: the most recently active of them, as an
  // owner with older, exited Master chats has several.
  const master = useApp((s) => s.masterTopic);

  const [back] = useState<Held | undefined>(refusedForms[0]);
  const [text, setText] = useState(() => withDraft(leftTyped(back), draft));
  const [attachments, setAttachments] = useState<Outgoing[]>(back?.attachments ?? []);
  /** How many picks are being made ready to attach. */
  const [preparing, setPreparing] = useState(0);
  const closed = useRef(false);
  /** The attached photo open in the editor, by its place. */
  const [editing, setEditing] = useState<number>();
  const opened = JSON.stringify([from, joins]);
  // Opened with a page's words, or from a project of its own, it starts as that says.
  const [resumed] = useState(back && draft === undefined && (back.opened === opened || (from === undefined && joins === undefined)) ? back : undefined);
  // The manager whose team it joins; a kept request's, while there is one: with it gone, the agent starts on its own.
  const [kept] = useState(() => (resumed?.inTeam && (store.state.topics[resumed.inTeam]?.state ?? "exited") !== "exited" ? resumed.inTeam : undefined));
  const inTeam = joins ?? kept;
  const lead = useApp((s) => (inTeam ? s.state.topics[inTeam]?.title : undefined));
  const [picked, setPicked] = useState<LaunchProject | undefined>(resumed?.project);
  /** A voice note whose start was refused, kept to be sent once one can. */
  const [note, setNote] = useState<VoiceNote | undefined>(back?.note);
  const [ephemeral, setEphemeral] = useState((draft === undefined && back?.ephemeral) || false);
  const [kind, setKind] = useState<"agent" | "manager" | "group">((draft === undefined && back?.kind) || "agent");
  const [pickingPlace, setPickingPlace] = useState(false);
  const [busy, setBusy] = useState<"start" | "master" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const field = useRef<RichFieldHandle>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const photos = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  const files = useRef<HTMLInputElement>(null);
  const attachMenu = useMenu();
  const recorderRef = useRef<Recorder>(null);
  if (!recorderRef.current) {
    recorderRef.current = new Recorder();
    recorderRef.current.onChange = () => store.changed();
  }
  const recorder = recorderRef.current;
  const recording = useApp(() => recorder.active);

  useEffect(() => {
    dialog.current?.showModal();
    // The keyboard comes up with the field, as on iOS.
    field.current?.focus();
    closed.current = false;
    if (back) setRefused(refusedForms.filter((held) => held !== back));
    return () => {
      closed.current = true;
      void recorder.finish(true);
    };
  }, [recorder, back]);
  /** A group is written to once it is made: a recording ends as it does with the form. */
  const toGroup = () => {
    void recorder.finish(true);
    setCancelling(false);
    setKind("group");
  };
  // Asked on every opening, as on iOS: a project or a new model may have come since. Again once
  // connected: a form opened before that has neither.
  useEffect(() => {
    if (online || !store.projects) void store.refreshProjects();
    if (online) void store.refreshLaunchOptions();
  }, [online]);
  useEffect(() => writeHere(DRAFT, text), [text]);

  const project = useChosenProject(projects, picked, projects && defaultProject(projects, from), from !== undefined);
  const managing = kind === "manager";
  const groupChats = useApp((s) => s.state.groupChats);
  const grouping = kind === "group" && groupChats && !inTeam;
  const { form, provider, choices, choice, team, picked: picks, lostPlace, runs, pickPlace, runName, nameRun, pickProvider, pickHeadless, pickLogin, setChoice, setTeam } = useNewAgent({ project, manager: managing, inTeam, back: resumed?.picks });
  const rowOf = useProjectRows(projects, provider, form.provider, managing);
  const after = idleWords(options?.ephemeral_after_ms ?? 30 * 60_000);
  const filled = !!text.trim() || attachments.length > 0;
  const uploading = useApp((s) => s.creatingUpload);
  // Its files and voice note are in this form alone.
  const holds = attachments.length > 0 || !!note;
  useEffect(() => (holds ? unfinished("Start or close the new agent first.") : undefined), [holds]);

  /** Why nothing starts there as picked, typed or spoken. */
  const refused = form.refused ?? undefined;
  /** The place or project itself is why, said under the choices. */
  const blocked = !!refused && refused === form.note;
  const both = !!note && filled;
  const canStart = (filled || !!note) && !both && !refused && busy === null && preparing === 0;
  // What a start was refused for may be past once it starts elsewhere, or what refuses it changes.
  const where = JSON.stringify(form.create);
  useEffect(() => setError(null), [where, form.refused]);

  const finish = () => {
    writeHere(DRAFT, "");
    onClose();
  };

  const start = async (voice = note) => {
    if (!project || busy !== null || preparing || (!voice && !filled)) return;
    if (refused) return setError(refused);
    if (voice && filled) return;
    setBusy("start");
    setError(null);
    const typed = text.trim();
    // Sent: the draft goes, and comes back only if the start is refused.
    writeHere(DRAFT, "");
    // Closed meanwhile, its chat opens unless something else is open by then.
    const opens = () => !closed.current || !pageCovered();
    const launch = { ...form.create, opens, ...(ephemeral ? { ephemeral: true } : {}), ...(inTeam ? { inTeam } : {}), voice, attachments: attachments.length ? attachments : undefined };
    const outcome = await store.createAgent({ ...launch, ...(managing ? { manager: true, members: [], task: typed } : { prompt: typed || undefined }) });
    setBusy(null);
    if (outcome.kind !== "done") {
      if (closed.current) setRefused([...refusedForms, { text, attachments, note: voice, kind, ephemeral, opened, project, picks, inTeam }]);
      // Where a later form holds words of its own, they stay the draft.
      if (!closed.current || !readHere(DRAFT, "")) writeHere(DRAFT, text);
      return setError(outcome.kind === "failed" ? outcome.message : (agentToast("create", "uncertain", outcome.message)?.text ?? outcome.message));
    }
    // Closed meanwhile, the draft and the screen are a later form's.
    if (!closed.current) finish();
  };

  const toMaster = () => {
    if (!master || busy !== null || preparing || both) return;
    if (note) store.sendVoice(master, note);
    else {
      if (!filled) return;
      store.send(text, master, undefined, attachments);
    }
    store.show({ kind: "topic", topic: master });
    finish();
  };

  // Kept until its start is taken, so a refusal loses nothing.
  const onNote = useCallback(
    (spoken: VoiceNote) => {
      setNote(spoken);
      void start(spoken);
    },
    [start],
  );

  const attach = async (list: File[]) => {
    // What is being sent takes nothing more.
    if (busy !== null) return;
    setPreparing((n) => n + 1);
    try {
      const prepared = await prepareFiles(list, attachments.length);
      setAttachments((a) => attachAll(a, prepared));
    } finally {
      setPreparing((n) => n - 1);
    }
  };

  const toMessage = () => field.current?.focus();

  return (
    <dialog
      ref={dialog}
      className="new-chat"
      aria-label={grouping ? "New group" : managing ? "New manager" : "New agent"}
      onCancel={(event) => {
        // React passes on the places' own Escape, which closes them alone.
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        // Escape closes an open menu first, never the screen behind it.
        if (recording || dialog.current?.querySelector("[role=menu], .project-menu__panel")) return;
        onClose();
      }}
      onPaste={(event) => {
        if (grouping) return;
        // Photos and files pasted anywhere here attach; the field takes the text.
        const pasted = readPaste(event.clipboardData);
        if (!pasted.files.length) return;
        event.preventDefault();
        void attach(pasted.files);
      }}
    >
      <div className="new-chat__panel">
        <header className="new-chat__head">
          <h2>
            <MenuButton
              label="Type"
              value={grouping ? "Group" : managing ? "Manager" : "Agent"}
              shown={grouping ? "New group" : managing ? "New manager" : "New agent"}
              className="new-chat__type"
              items={[
                { label: "Agent", detail: "Does what you ask itself", selected: !managing && !grouping, onSelect: () => setKind("agent") },
                { label: "Manager", detail: "Runs a team of agents in the project", selected: managing, onSelect: () => setKind("manager") },
                ...(groupChats && !inTeam ? [{ label: "Group", detail: "Several agents in one chat", selected: grouping, onSelect: toGroup }] : []),
              ]}
            />
          </h2>
          {inTeam && (
            <p className="new-chat__team" data-testid="new-chat-in-team">
              Joins {lead ?? "the manager"}'s team
            </p>
          )}
          <span className="new-chat__spacer" />
          {!grouping && (
            <>
              {ephemeral && (
                <span className="new-chat__deletes" role="status">
                  Deletes after {after} idle
                </span>
              )}
              <span className="new-chat__ephemeral">
                {!ephemeral && <span aria-hidden>Ephemeral</span>}
                <Switch checked={ephemeral} label="Ephemeral" onChange={setEphemeral} />
              </span>
            </>
          )}
          {/* While it starts, the screen may close: the agent still gets its message once ready. */}
          <Button variant="ghost" size="sm" onClick={onClose} disabled={recording}>
            {busy === "start" ? "Close" : "Cancel"}
          </Button>
        </header>
        {grouping ? (
          <NewGroup onClose={onClose} />
        ) : (
          <>
            {attachments.length > 0 && (
              <AttachmentTray
                attachments={attachments}
                onRemove={(i) => {
                  setAttachments((a) => a.filter((_, j) => j !== i));
                  setEditing(undefined);
                }}
                onEdit={setEditing}
              />
            )}
            {editing !== undefined && attachments[editing]?.kind === "photo" && (
              <PhotoEditor
                photo={attachments[editing]}
                onCancel={() => setEditing(undefined)}
                onDone={(edited) => {
                  // In its place, as the chat composer does.
                  const at = editing;
                  setAttachments((a) => a.map((x, j) => (j === at ? edited : x)));
                  setEditing(undefined);
                }}
              />
            )}
            <div className="new-chat__editor">
              {recording ? (
                <RecordingBar recorder={recorder} cancelling={cancelling} />
              ) : (
                <RichField
                  ref={field}
                  className="new-chat__field"
                  value={text}
                  onChange={setText}
                  label={managing ? "Request" : "First message"}
                  placeholder={managing ? "What should the team get done?" : "What should it do?"}
                  onKeyDown={(event) => {
                    // Enter starts it, as Enter sends in a chat; Shift+Enter is a new line.
                    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      if (canStart) void start();
                    }
                  }}
                />
              )}
            </div>
            {note && busy !== "start" && (
              <div className="tray new-chat__note" aria-label="Voice note">
                <span className="new-chat__spoken">
                  <Mic size={14} aria-hidden /> Voice note, {duration(note.duration * 1000)}
                </span>
                <button type="button" className="new-chat__unsay" onClick={() => setNote(undefined)} aria-label="Remove the voice note">
                  <X size={14} />
                </button>
              </div>
            )}
            <div className="new-chat__choices">
              <ProjectPicker projects={projects} chosen={project} rowOf={rowOf} onPick={setPicked} />
              {project && <HostPick project={project} form={form} runs={runs} onOpen={() => setPickingPlace(true)} />}
              <RunName form={form} value={runName} onChange={nameRun} onEnter={toMessage} />
              <div className="new-chat__agent" role="group" aria-label="Agent">
                <ProviderMenu form={form} onChange={pickProvider} />
                {form.logins.length > 1 && <LoginMenu logins={form.logins} onPick={pickLogin} />}
                {choices && form.settled && <ChoicePicker key={choices.provider} quiet provider={choices} efforts={form.efforts} start={form.default} choice={choice} onChange={setChoice} onModelEnter={toMessage} />}
                {!form.settled && <ReadingChoices quiet />}
              </div>
              <HeadlessPick form={form} disabled={busy !== null} onChange={pickHeadless} />
              {managing && choices && (
                <div className="new-chat__team-row" role="group" aria-label="Its team">
                  <span className="new-chat__whose" aria-hidden>
                    Its team runs on
                  </span>
                  <ChoicePicker key={`team-${choices.provider}`} quiet team provider={choices} efforts={form.team_efforts} start={form.team_default} choice={team} onChange={setTeam} onModelEnter={toMessage} names={{ model: "Team model", effort: "Team effort" }} />
                </div>
              )}
            </div>
            <div className="new-chat__notes">
              {form.note && (
                <p className={blocked ? "new-chat__where is-refused" : "new-chat__where"} role={blocked ? "alert" : undefined}>
                  {form.note}
                </p>
              )}
              {form.notes.length > 0 && (
                <div className="placement" data-testid="new-chat-placement">
                  {form.notes.map((note) => (
                    <p key={note}>{note}</p>
                  ))}
                </div>
              )}
              {busy === "start" && uploading !== undefined && <p role="status">Uploading {Math.floor(uploading * 100)}%</p>}
              {busy === "start" && uploading === undefined && text.trim() && <p>It gets your message once it is ready.</p>}
              {both && <p className="new-chat__refused">A voice note goes alone: clear the message, or remove the note.</p>}
              {error && error !== form.note && (
                <p className="new-chat__error" role="alert">
                  {error}
                </p>
              )}
            </div>
            <footer className="new-chat__foot">
              <Button variant="ghost" label="Attach" icon={<Plus size={18} />} onClick={attachMenu.fromButton} disabled={recording || busy !== null} />
              <FormatBar field={field} className="new-chat__format" />
              <span className="new-chat__spacer" />
              {/* Always there for an agent, waiting for something to send. */}
              {master && !managing && !inTeam && (
                <Button variant="ghost" className="new-chat__master" icon={<Crown size={15} />} onClick={toMaster} disabled={!(filled || note) || both || busy !== null || preparing > 0 || recording} label={NEW_AGENT_WORDS.to_master_said} title="Send this to the Master's chat instead">
                  {NEW_AGENT_WORDS.to_master}
                </Button>
              )}
              {/* A voice note goes alone: with something typed or attached the mic waits. */}
              {(voiceOn || recording) && (
                <span className="new-chat__mic">
                  <VoiceButton waits={recording ? undefined : busy !== null ? "It is starting" : note ? "Send or remove the voice note first" : filled ? "A voice note goes alone: clear the message to record one" : refused} recorder={recorder} onNote={onNote} cancelling={cancelling} setCancelling={setCancelling} />
                </span>
              )}
              <Button variant="primary" className="new-chat__start" busy={busy === "start"} disabled={!canStart || recording} onClick={() => void start()} label={busy === "start" ? "Starting" : project ? `Start the ${managing ? "manager" : "agent"} in ${project.name}` : "Start"} title={`Start the ${managing ? "manager" : "agent"} (Enter)`}>
                Start
              </Button>
            </footer>
          </>
        )}
      </div>
      <input ref={photos} type="file" accept="image/*,video/*" multiple hidden onChange={(e) => void attach([...(e.target.files ?? [])]).then(() => (e.target.value = ""))} />
      <input ref={files} type="file" multiple hidden onChange={(e) => void attach([...(e.target.files ?? [])]).then(() => (e.target.value = ""))} />
      <input ref={camera} type="file" accept="image/*" capture="environment" hidden aria-label="Take a photo" onChange={(e) => void attach([...(e.target.files ?? [])]).then(() => (e.target.value = ""))} />
      {attachMenu.at && (
        <Menu
          at={attachMenu.at}
          within={dialog.current}
          onClose={attachMenu.close}
          items={[
            { label: "Photos", icon: <ImagePlus size={15} />, onSelect: () => photos.current?.click() },
            ...(finePointer() ? [] : [{ label: "Camera", icon: <Camera size={15} />, onSelect: () => camera.current?.click() }]),
            { label: "File", icon: <Paperclip size={15} />, onSelect: () => files.current?.click() },
          ]}
        />
      )}
      {pickingPlace && project && form.place && <PlacePicker project={project} lost={lostPlace} chosen={form.place.place} onPick={pickPlace} onClose={() => setPickingPlace(false)} />}
    </dialog>
  );
}

/** The project's choice: its name in the row, its list searchable when long, opening where there is room. */
function ProjectPicker({ projects, chosen, rowOf, onPick }: { projects?: LaunchProject[]; chosen?: LaunchProject; rowOf: (p: LaunchProject) => ProjectRow; onPick: (p: LaunchProject) => void }) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const projectsError = useApp((s) => s.projectsError);
  const found = useMemo(() => rankProjects(projects ?? [], query), [projects, query]);
  const long = (projects?.length ?? 0) > 7;
  useEffect(() => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      if (!panel.current?.contains(event.target as Node) && !button.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  // Below its button, or above where more of the window is free.
  useLayoutEffect(() => {
    if (!open || !panel.current || !button.current) return;
    const at = button.current.getBoundingClientRect();
    const height = window.visualViewport?.height ?? window.innerHeight;
    const below = height - at.bottom - GAP * 2;
    const above = at.top - GAP * 2;
    const up = below < PANEL && above > below;
    panel.current.classList.toggle("is-up", up);
    panel.current.style.maxHeight = `${Math.min(PANEL, up ? above : below)}px`;
  }, [open]);
  useEffect(() => {
    panel.current?.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  }, [active]);
  const pick = (p: LaunchProject) => {
    onPick(p);
    setOpen(false);
    setQuery("");
  };
  return (
    <div className="project-menu">
      <button ref={button} type="button" className="pick pick--project" aria-haspopup="listbox" aria-expanded={open} aria-label={`Project: ${chosen?.name ?? "none"}`} onClick={() => setOpen(!open)}>
        {chosen && <ProjectSquare project={launchTitle(chosen)} />}
        <span className="pick__value">{chosen?.name ?? (!projects ? "Projects…" : projects.length ? "Choose a project" : "No projects yet")}</span>
        <ChevronDown size={12} className="pick__chevron" aria-hidden />
      </button>
      {open && (
        <div
          ref={panel}
          className="project-menu__panel"
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
              button.current?.focus();
            }
          }}
        >
          {long && (
            <span className="search">
              <Search size={15} aria-hidden />
              <input
                autoFocus
                value={query}
                placeholder="Find a project"
                aria-label="Find a project"
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActive(0);
                }}
                onKeyDown={(e) => {
                  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                    e.preventDefault();
                    setActive((i) => Math.max(0, Math.min(found.length - 1, i + (e.key === "ArrowDown" ? 1 : -1))));
                  } else if (e.key === "Enter" && found[active] && !rowOf(found[active]).no_pick) {
                    e.preventDefault();
                    pick(found[active]);
                  }
                }}
              />
            </span>
          )}
          <div className="project-menu__list" role="listbox" aria-label="Projects">
            {!projects && (projectsError ? <p className="project-picker__none">{projectsError}</p> : <Spinner label="Loading projects" />)}
            {projects && !projects.length && <p className="project-picker__none">No projects yet.</p>}
            {projects && projects.length > 0 && !found.length && <p className="project-picker__none">No project matches “{query.trim()}”.</p>}
            {found.map((p, i) => (
              <ProjectOption key={launchKey(p)} project={p} row={rowOf(p)} refused={rowOf(p).no_pick} query={query} active={i === active && long} chosen={chosen === p} onPick={() => pick(p)} />
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
