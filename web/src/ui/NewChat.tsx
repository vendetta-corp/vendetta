// The new chat screen: one big composer, the project and ephemeral at its top, under them
// the project's place, and what the agent runs on as chips. Send starts an agent with the text as its first
// message; To Master sends it to the Master's chat instead.
import { ArrowUp, Camera, Check, ChevronDown, Crown, Folder, ImagePlus, Paperclip, Plus, Search, Flame } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { readPaste } from "../kit/clipboard";
import { type Choice, type LaunchProject, choiceArgs, launchableProviders, sandboxOnlyWords, sandboxProvider, sandboxProviders, launchNote, launchPlace, defaultLabel, defaultProject, idleWords, keepChoice, launchKey, launchProjects, launchWhere, CHATS_NOTE, modelName, modelProblem, providerChoices, rankProjects, shortPath, teamArg } from "../kit/launch";
import { withDraft } from "../kit/forward";
import { Recorder, type VoiceNote } from "../model/recorder";
import { readLocal, writeLocal } from "../model/storage";
import { type Outgoing, store, useApp } from "../model/store";
import { Button, Dialog, Menu, type MenuItem, ProviderIcon, Spinner, cx, providerName, useMenu } from "./common";
import { AttachmentTray, RecordingBar, VoiceButton, attachAll, prepareFiles } from "./Composer";
import { PhotoEditor } from "./PhotoEditor";
import { FormatBar, RichField, type RichFieldHandle } from "./RichField";
import { SandboxDialog } from "./Sharing";
import { PlaceLine, PlacePicker } from "./Places";
import { HOST, shownPlace, startsThere } from "../kit/places";
import { harnessVerdict, loginValue, useAllowedPick, useLoginPick } from "./loginPick";
import { placementNotes } from "../kit/placement";
import { ChoicePicker, teamDefaults } from "./TeamChoices";
import { highlight } from "./TopicRow";
import { finePointer } from "./viewport";

const DRAFT = "newChatDraft";

/**
 * `draft`, from a page's New agent, leads the first message, before what was
 * left typed here; `project` is picked when it is one of the list's.
 */
export function NewChat({ project: from, draft, inTeam, onClose }: { project?: string; draft?: string; inTeam?: string; onClose: () => void }) {
  const listed = useApp((s) => s.projects);
  const sandboxes = useApp((s) => s.sandboxes[""]);
  const received = useApp((s) => s.state.shares?.received);
  const jobs = useApp((s) => s.state.jobs);
  const projects = useMemo(
    () => (listed || sandboxes?.length || received?.some((r) => r.group) ? launchProjects(listed ?? [], sandboxes ?? [], received ?? [], jobs) : undefined),
    [listed, sandboxes, received, jobs],
  );
  const options = useApp((s) => s.launchOptions);
  const online = useApp((s) => s.link.kind === "online");
  const harnesses = useApp((s) => s.harnesses);
  const simple = useApp((s) => s.simple);
  const voiceOn = useApp((s) => s.state.transcription);
  // The Master's chat as the list shows it: the most recently active of them, as an
  // owner with older, exited Master chats has several.
  const master = useApp((s) => s.masterTopic);
  // The manager whose team it joins.
  const lead = useApp((s) => (inTeam ? s.state.topics[inTeam]?.title : undefined));

  const [text, setText] = useState(() => withDraft(readLocal(DRAFT, ""), draft));
  const [attachments, setAttachments] = useState<Outgoing[]>([]);
  /** The attached photo open in the editor, by its place. */
  const [editing, setEditing] = useState<number>();
  const [picked, setPicked] = useState<string | undefined>(undefined);
  const [ephemeral, setEphemeral] = useState(false);
  const [kind, setKind] = useState<"agent" | "manager">("agent");
  const [provider, setProvider] = useState<string>(() => readLocal("newAgentProvider", ""));
  const [choice, setChoice] = useState<Choice>({ model: "", effort: "" });
  const [teamPick, setTeamPick] = useState<Choice>({ model: "", effort: "" });
  const [choosing, setChoosing] = useState(false);
  const [making, setMaking] = useState(false);
  /** The place picked for the project; none is its default. */
  const [placePick, setPlacePick] = useState<string>();
  const [pickingPlace, setPickingPlace] = useState(false);
  /** The projects offered when New project opened: the first new one after is where it starts. */
  const madeFrom = useRef<ReadonlySet<string>>(undefined);
  const [busy, setBusy] = useState<"start" | "master" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const field = useRef<RichFieldHandle>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const photos = useRef<HTMLInputElement>(null);
  const camera = useRef<HTMLInputElement>(null);
  const files = useRef<HTMLInputElement>(null);
  const attachMenu = useMenu();
  const providerMenu = useMenu();
  const loginMenu = useMenu();
  const kindMenu = useMenu();
  const recorderRef = useRef<Recorder>(null);
  if (!recorderRef.current) {
    recorderRef.current = new Recorder();
    recorderRef.current.onChange = () => store.changed();
  }
  const recorder = recorderRef.current;
  const recording = useApp(() => recorder.active);

  useEffect(() => {
    store.refreshProjects();
    void store.refreshSandboxes();
    dialog.current?.showModal();
    // The keyboard comes up with the field, as on iOS.
    field.current?.focus();
    return () => void recorder.finish(true);
  }, [recorder]);
  useEffect(() => {
    if (online && !store.launchOptions) void store.refreshLaunchOptions();
  }, [online]);
  useEffect(() => writeLocal(DRAFT, text), [text]);

  useEffect(() => {
    const before = madeFrom.current;
    const made = before && projects?.find((p) => !before.has(launchKey(p)));
    if (!made) return;
    madeFrom.current = undefined;
    setPicked(launchKey(made));
  }, [projects]);
  const project = (picked !== undefined ? projects?.find((p) => launchKey(p) === picked) : undefined) ?? (projects ? defaultProject(projects, from) : undefined);
  // Another project starts on its own default.
  const projectKey = project && launchKey(project);
  useEffect(() => setPlacePick(undefined), [projectKey]);
  // Where it starts: a shared project, one with no record, and Chats with only this host list no places.
  const place = shownPlace(project, placePick);
  const placeRefuses = !!place && !startsThere(place, !!project?.chats);
  const sandboxOnly = (p: LaunchProject) => !!p.group || store.launchPlace(p.name) === "sandbox";
  const inSandbox = !!project && sandboxOnly(project);
  // In a sandbox, the chosen harness when sandboxes run it, else one they do.
  const chosenProvider = inSandbox ? (sandboxProvider(harnesses, provider, options?.default_provider) ?? "") : provider;
  const offered = providerChoices(options, chosenProvider);
  // What the place denies, by its name; this worker's own is `host`. The login it starts on, and the models offered: that login's.
  const placeKey = place?.place ?? HOST;
  const { row, login, choices, pick: pickLogin, arg: loginArg, reset: resetLogin } = useLoginPick(options, placeKey, offered);
  const managing = kind === "manager";
  const problem = modelProblem(choice.model) ?? (managing ? modelProblem(teamPick.model) : undefined);
  const after = idleWords(options?.ephemeral_after_ms ?? 30 * 60_000);
  const filled = !!text.trim() || attachments.length > 0;
  // Photos and files go with a new agent's first message, never a manager's request; voice goes with both.
  const admin = useApp((s) => s.state.admin);
  const startsAt = inSandbox ? "sandbox" : project ? store.launchPlace(project.name) : launchPlace(admin, false);
  const uploading = useApp((s) => s.creatingUpload);
  const takesFiles = !managing;
  const filesRefused = attachments.length > 0 && !takesFiles;

  /** Picks harness `value`; one the place moved to is not remembered as the owner's. */
  const changeProvider = (value: string, remember = true) => {
    // A harness the place refuses takes no pick, wherever a control lets it through.
    if (!inSandbox && harnessVerdict(options, placeKey, value).denied && !harnessVerdict(options, placeKey, provider).denied) return;
    const next = providerChoices(options, value);
    setChoice(keepChoice(choice, choices, next));
    setTeamPick(keepChoice(teamPick, choices, next));
    setProvider(value);
    // Another harness starts on its own default login.
    resetLogin();
    if (remember) writeLocal("newAgentProvider", value);
  };
  // A place that denies the chosen harness moves the pick to one it allows; a model of another login is dropped.
  const harnessDenied = useAllowedPick({ options, harnesses, place: placeKey, provider, active: !inSandbox, changeProvider: (p) => changeProvider(p, false), offered, choices, login, model: choice.model, clearModel: () => setChoice({ ...choice, model: "" }) });
  // What the place refuses, harnesses first, then the chosen harness's logins; none in a sandbox project.
  const loginLabel = row?.find((l) => loginValue(l) === loginValue(login))?.label ?? "None allowed here";
  const notes = simple || inSandbox ? [] : placementNotes(options, placeKey, provider, providerName);
  const canStart = filled && !!project && !problem && busy === null && !filesRefused && !placeRefuses && !harnessDenied;

  const finish = () => {
    writeLocal(DRAFT, "");
    onClose();
  };

  const start = async (voice?: VoiceNote) => {
    if (!project || busy !== null || problem || placeRefuses) return;
    if (!voice && !filled) return;
    setBusy("start");
    setError(null);
    const typed = text.trim();
    // Sent: the draft goes, and comes back only if the start is refused.
    writeLocal(DRAFT, "");
    const where = { ...launchWhere(project, placePick), ...(ephemeral ? { ephemeral: true } : {}), ...(inTeam ? { inTeam } : {}) };
    // Simple leaves the provider and its model and effort to the server, but in a sandbox.
    const runs = simple ? { provider: inSandbox ? chosenProvider || undefined : undefined } : { provider: chosenProvider || undefined, ...choiceArgs(choice), ...(inSandbox ? {} : loginArg) };
    const outcome =
      managing && !simple
        ? await store.createAgent({ ...where, ...runs, manager: true, members: [], task: voice ? undefined : typed, team: teamArg(choices?.provider, teamPick), voice })
        : await store.createAgent({ ...where, ...runs, prompt: typed || undefined, attachments: attachments.length ? attachments : undefined, voice });
    setBusy(null);
    if (outcome.kind === "failed") {
      writeLocal(DRAFT, text);
      return setError(outcome.message);
    }
    finish();
  };

  const toMaster = (voice?: VoiceNote) => {
    if (!master || busy !== null) return;
    if (voice) store.sendVoice(master, voice);
    else {
      if (!filled) return;
      store.send(text, master, undefined, attachments);
    }
    store.show({ kind: "topic", topic: master });
    finish();
  };

  const onNote = useCallback((note: VoiceNote) => void start(note), [start]);

  const attach = async (list: File[]) => {
    const prepared = await prepareFiles(list, attachments.length);
    setAttachments((a) => attachAll(a, prepared));
  };

  const providerItems: MenuItem[] = (inSandbox ? sandboxProviders(harnesses) : ["", ...launchableProviders(options, harnesses)]).map((p) => ({
    label: p ? providerName(p) : defaultLabel(options?.default_provider ? providerName(options.default_provider) : undefined),
    icon: p ? <ProviderIcon provider={p} size={14} decorative /> : undefined,
    selected: chosenProvider === p,
    ...(() => {
      const v = inSandbox ? undefined : harnessVerdict(options, placeKey, p);
      return v?.denied ? { disabled: true, detail: v.reason } : {};
    })(),
    onSelect: () => changeProvider(p),
  }));
  const providerLabel = chosenProvider ? providerName(chosenProvider) : options?.default_provider ? providerName(options.default_provider) : "Default";
  const modelLabel = choice.model ? modelName(choices, choice.model) : "Default model";
  const effortLabel = choice.effort || "default effort";

  return (
    <dialog
      ref={dialog}
      className="new-chat"
      aria-label="New chat"
      onCancel={(event) => {
        event.preventDefault();
        // Escape closes an open menu first, never the screen behind it.
        if (recording || dialog.current?.querySelector("[role=menu], .project-menu__panel")) return;
        onClose();
      }}
      onPaste={(event) => {
        // Photos and files pasted anywhere here attach; the field takes the text.
        const pasted = readPaste(event.clipboardData);
        if (!pasted.files.length) return;
        event.preventDefault();
        void attach(pasted.files);
      }}
    >
      <div className="new-chat__panel">
        <header className="new-chat__bar">
          {/* While it starts, the screen may close: the agent still gets its message once ready. */}
          <Button variant="ghost" onClick={onClose} disabled={recording}>
            {busy === "start" ? "Close" : "Cancel"}
          </Button>
          <span className="new-chat__spacer" />
          <button
            type="button"
            className={cx("new-chat__ephemeral", ephemeral && "is-on")}
            aria-label="Ephemeral"
            aria-pressed={ephemeral}
            title={ephemeral ? `Ephemeral: deletes after ${after} idle` : "Ephemeral: delete this chat once idle"}
            onClick={() => setEphemeral(!ephemeral)}
          >
            <Flame size={18} aria-hidden />
          </button>
          <ProjectPicker projects={projects} chosen={project} runs={(p) => !sandboxOnly(p) || !provider || sandboxProviders(harnesses).includes(provider)} onPick={(p) => {
            madeFrom.current = undefined;
            setPicked(launchKey(p));
          }} onMake={() => {
            madeFrom.current = new Set((projects ?? []).map(launchKey));
            setMaking(true);
          }} simple={simple} />
        </header>
        {inTeam && (
          <p className="new-chat__note" data-testid="new-chat-in-team">
            Joins {lead ?? "the manager"}’s team
          </p>
        )}
        {project && place && <PlaceLine project={project} place={place} onOpen={() => setPickingPlace(true)} />}
        {notes.length > 0 && (
          <div className="new-chat__placement muted small" data-testid="new-chat-placement">
            {notes.map((note) => (
              <p key={note}>{note}</p>
            ))}
          </div>
        )}
        {ephemeral && (
          <p className="new-chat__note" role="status">
            <Flame size={13} aria-hidden /> Deletes after {after} idle
          </p>
        )}
        <FormatBar field={field} className="new-chat__format" />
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
              placeholder={managing ? "What should it get done?" : "What should it do?"}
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
        {busy === "start" && uploading !== undefined && <p className="muted small new-chat__starting" role="status">Uploading {Math.floor(uploading * 100)}%</p>}
        {busy === "start" && uploading === undefined && text.trim() && !managing && <p className="muted small new-chat__starting">It gets your message once it is ready.</p>}
        {/* Where it starts, as New agent always said; Simple leaves it out. */}
        {!simple && <p className="muted small new-chat__place">{launchNote(startsAt, managing)}</p>}
        {filesRefused && <p className="muted small new-chat__refused">A manager’s request is text or a voice note: remove the attachments, or start an Agent.</p>}
        {error && (
          <p className="new-chat__error" role="alert">
            {error}
          </p>
        )}
        <footer className="new-chat__foot">
          {/* A manager's request is text or a voice note, as on iOS. */}
          {takesFiles && <Button variant="ghost" label="Attach" icon={<Plus size={20} />} onClick={attachMenu.fromButton} disabled={recording} />}
          {!simple && (
            <div className="new-chat__chips" role="group" aria-label="Agent">
              <button type="button" className="q-chip new-chat__chip" onClick={providerMenu.fromButton} aria-label={`Provider: ${providerLabel}`} aria-haspopup="menu">
                {(chosenProvider || options?.default_provider) && <ProviderIcon provider={chosenProvider || options?.default_provider || ""} decorative />}
                {providerLabel} <ChevronDown size={12} aria-hidden />
              </button>
              {!inSandbox && row && row.length > 0 && (
                <button type="button" className="q-chip new-chat__chip" onClick={loginMenu.fromButton} aria-label={`Login: ${loginLabel}`} aria-haspopup="menu">
                  <span className="muted">Login</span> {loginLabel} <ChevronDown size={12} aria-hidden />
                </button>
              )}
              {choices && (
                <button type="button" className={cx("q-chip new-chat__chip", !!problem && "is-wrong")} onClick={() => setChoosing(true)} aria-label={`Model and effort: ${modelLabel}, ${effortLabel}`}>
                  <span className={cx(modelLabel === choice.model && "mono")}>{modelLabel}</span> · {effortLabel} <ChevronDown size={12} aria-hidden />
                </button>
              )}
              <button type="button" className="q-chip new-chat__chip" onClick={kindMenu.fromButton} aria-label={`Type: ${managing ? "Manager" : "Agent"}`} aria-haspopup="menu">
                {managing ? "Manager" : "Agent"} <ChevronDown size={12} aria-hidden />
              </button>
            </div>
          )}
          <span className="new-chat__spacer" />
          {/* Always there for an agent, beside the mic while empty, waiting for something to send. */}
          {master && !managing && !inTeam && (
            <Button variant="secondary" icon={<Crown size={15} />} onClick={() => toMaster()} disabled={!filled || busy !== null || recording} title="Send this to the Master’s chat instead">
              To Master
            </Button>
          )}
          {!filled && (voiceOn || recording) ? (
            <VoiceButton recorder={recorder} onNote={onNote} cancelling={cancelling} setCancelling={setCancelling} />
          ) : (
            <button
              type="button"
              className="send-button"
              onClick={() => void start()}
              disabled={!canStart}
              aria-label={project ? `Start in ${project.name}` : "Send"}
              title={`Start the ${managing ? "manager" : "agent"} (Enter)`}
            >
              {busy === "start" ? <Spinner size={16} label="Starting" /> : <ArrowUp size={18} />}
            </button>
          )}
        </footer>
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
      {providerMenu.at && <Menu at={providerMenu.at} within={dialog.current} onClose={providerMenu.close} items={providerItems} />}
      {loginMenu.at && row && (
        <Menu
          at={loginMenu.at}
          within={dialog.current}
          onClose={loginMenu.close}
          title="Login"
          items={row.map((l) => ({
            label: l.label,
            selected: loginValue(l) === loginValue(login),
            ...(!l.allowed ? { disabled: true, detail: l.reason } : {}),
            onSelect: () => pickLogin(loginValue(l)),
          }))}
        />
      )}
      {kindMenu.at && (
        <Menu
          at={kindMenu.at}
          within={dialog.current}
          onClose={kindMenu.close}
          items={[
            { label: "Agent", selected: !managing, onSelect: () => setKind("agent") },
            { label: "Manager", hint: "Runs a team of agents in the project", selected: managing, onSelect: () => setKind("manager") },
          ]}
        />
      )}
      {choosing && choices && (
        <Dialog title="Model and effort" onClose={() => setChoosing(false)} footer={<Button variant="primary" onClick={() => setChoosing(false)} disabled={!!problem}>Done</Button>}>
          <div className="launch-choices">
            <ChoicePicker key={choices.provider} provider={choices} choice={choice} onChange={setChoice} onModelEnter={() => !problem && setChoosing(false)} />
            {managing && (
              <ChoicePicker key={`team-${choices.provider}`} provider={choices} choice={teamPick} onChange={setTeamPick} names={{ model: "Team model", effort: "Team effort" }} defaults={teamDefaults(choices, options, project?.name)} />
            )}
          </div>
        </Dialog>
      )}
      {pickingPlace && project && place && (
        <PlacePicker project={project} chosen={place.place} onPick={(picked) => setPlacePick(picked === project.defaultPlace ? undefined : picked)} onClose={() => setPickingPlace(false)} />
      )}
      {making && (
        <SandboxDialog
          onClose={() => {
            setMaking(false);
            store.refreshProjects();
            void store.refreshSandboxes();
          }}
        />
      )}
    </dialog>
  );
}

/** The project dropdown: a compact button with the project's name, its menu searchable when long. */
function ProjectPicker({ projects, chosen, runs, onPick, onMake, simple }: { projects?: LaunchProject[]; chosen?: LaunchProject; runs: (p: LaunchProject) => boolean; onPick: (p: LaunchProject) => void; onMake: () => void; simple: boolean }) {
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
  const pick = (p: LaunchProject) => {
    onPick(p);
    setOpen(false);
    setQuery("");
  };
  return (
    <div className="project-menu">
      <button ref={button} type="button" className="project-menu__button" aria-haspopup="listbox" aria-expanded={open} aria-label={`Project: ${chosen?.name ?? "none"}`} onClick={() => setOpen(!open)}>
        <Folder size={15} aria-hidden />
        <span className="project-menu__name">{chosen?.name ?? (!projects ? "Projects…" : projects.length ? "Choose a project" : "No projects yet")}</span>
        <ChevronDown size={14} aria-hidden />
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
                  } else if (e.key === "Enter" && found[active] && runs(found[active])) {
                    e.preventDefault();
                    pick(found[active]);
                  }
                }}
              />
            </span>
          )}
          <div className="project-menu__list" role="listbox" aria-label="Projects">
            {!projects && (projectsError ? <p className="muted small">{projectsError}</p> : <Spinner label="Loading projects" />)}
            {projects && !projects.length && <p className="muted small project-menu__none">No projects yet. An agent starts in a project: make one, empty, cloned from a URL, or one of your folders.</p>}
            {projects && projects.length > 0 && !found.length && <p className="muted small project-menu__none">No project matches “{query.trim()}”.</p>}
            {found.map((p, i) => (
              <button
                type="button"
                role="option"
                key={launchKey(p)}
                aria-selected={chosen === p}
                className={cx("project-option", i === active && long && "is-active", chosen === p && "is-chosen")}
                disabled={!runs(p)}
                title={runs(p) ? undefined : `Its sandbox runs ${sandboxOnlyWords(store.harnesses)}`}
                onClick={() => pick(p)}
              >
                <Folder size={16} aria-hidden />
                <span className="project-option__text">
                  <span className="project-option__name">{highlight(p.name, query)}</span>
                  {/* Simple names a folder only where two projects share a name. */}
                  {p.chats ? <span className="muted small">{CHATS_NOTE}</span> : p.by ? <span className="muted small">Shared by {p.by}</span> : (!simple || projects!.filter((o) => o.name === p.name).length > 1) && <span className="mono muted">{highlight(shortPath(p.cwd), query)}</span>}
                </span>
                {chosen === p && <Check size={16} className="project-option__check" aria-hidden />}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="project-picker__more"
            onClick={() => {
              setOpen(false);
              onMake();
            }}
          >
            <Plus size={15} aria-hidden /> New project…
          </button>
        </div>
      )}
    </div>
  );
}
