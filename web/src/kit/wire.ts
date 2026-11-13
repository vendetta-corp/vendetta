// Generated from crates/app-wire/src/lib.rs by its wire_types_are_current test; do not edit.
/** A button that confirms something irreversible, or backs out. */
export type ButtonRole = "destructive" | "cancel";

export interface Button {
	text: string;
	data: string;
	role?: ButtonRole;
}

/** Literal text with bold UTF-16 ranges. */
export interface Styled {
	text: string;
	bold?: [number, number][];
}

/** What a track's text is, which says what a change to it means. */
export type SubtitleRole = "narration" | "onscreen" | "subtitles";

/** A video's timed text track, kept as normalized WebVTT. */
export interface Subtitle {
	/** The kept copy, `m-` and 32 hex digits. */
	id: string;
	/** The file as the agent named it. */
	file_name: string;
	role: SubtitleRole;
	/** What clients call it: the link's text, the name's words, or the role. */
	label: string;
	/** A language tag from the file's name, such as `en` or `pt-BR`. */
	language?: string;
	/** Its cues; 0 once the copy is gone. */
	cues: number;
}

/** An attachment; `fetch` returns its bytes. */
export interface BlobRef {
	id: string;
	mime: string;
	size: number;
	width?: number;
	height?: number;
	file_name?: string;
	/** Seconds of a voice note or spoken reply. */
	duration?: number;
	/** Milliseconds of a video or audio file. */
	duration_ms?: number;
	/**
	 * A video's frames a second: its first video track's samples over
	 * their length, a variable rate's average, to three decimals.
	 */
	frame_rate?: number;
	/**
	 * A video's timed text tracks, in link order: each streams through
	 * `media` as WebVTT.
	 */
	subtitles?: Subtitle[];
}

export interface MarkRect {
	x: number;
	y: number;
	w: number;
	h: number;
}

/** A freehand highlight: `width` is a fraction of the image's width. */
export interface MarkStroke {
	width: number;
	points: [number, number][];
}

/** What a cue mark suggests doing to its cue. */
export type CueEdit = "change" | "remove" | "add";

/**
 * The owner's note on a place in a photo, video, or audio file: a region of a
 * photo, a frame (`at_ms`) or segment (`start_ms`..`end_ms`) of a video,
 * optionally with a region on it, or a time or segment of an audio file, with
 * no region; or a cue of a video's track (`track`, `cue`), with a suggested
 * change to it (`cue_edit`, `suggest`) or a note alone. Coordinates are 0..1 of the image as displayed, from
 * its top left.
 */
export interface Mark {
	/** Its shown order, 1 to N across the message. */
	number: number;
	/** The blob it marks: on a stored message, the server's `m-` copy. */
	blob: string;
	note?: string;
	at_ms?: number;
	start_ms?: number;
	end_ms?: number;
	rect?: MarkRect;
	stroke?: MarkStroke;
	/** The subtitle track of `blob` a cue mark is on. */
	track?: string;
	/**
	 * Its cue's number in the track, from 1; for an added cue, the cue it
	 * follows (0 before the first).
	 */
	cue?: number;
	cue_edit?: CueEdit;
	/** The owner's wording for a changed or added cue. */
	suggest?: string;
}

export interface QuestionOption {
	number: number;
	label: string;
	detail?: string;
	recommended: boolean;
	selected: boolean;
	/** The button data that picks this option. */
	data: string;
}

/** One page of a native question menu. */
export interface Question {
	/** The page's place among several questions; absent on the review page. */
	step?: number;
	steps?: number;
	/** The review page lists every answer before submitting. */
	review: boolean;
	prompt: string;
	multi: boolean;
	/** No options: the answer is typed. */
	freeform: boolean;
	options: QuestionOption[];
	/** Custom, note, done, back, submit, and cancel, in that order. */
	actions: Button[];
	/** The custom answer and note given so far. */
	extras: string[];
	/** Picking an option answers at once. */
	submits_on_pick: boolean;
	/**
	 * The menu takes no more answers: answered, cancelled, or resolved in the
	 * agent's terminal. Its buttons are gone.
	 */
	resolved?: boolean;
}

/** One question of an answer, as asked, with what was picked or typed. */
export interface AnsweredItem {
	header?: string;
	question: string;
	/** The options picked, in their order. */
	choices?: string[];
	custom?: string;
	note?: string;
}

/** What the owner answered to an agent's question, once the agent took it. */
export interface Answered {
	/** Cancelled instead of answered. */
	cancelled: boolean;
	items: AnsweredItem[];
}

export type PlanStatus = "pending" | "active" | "done" | "blocked" | "abandoned";

export interface PlanItem {
	text: string;
	status: PlanStatus;
}

export interface PlanPhase {
	name: string;
	items: PlanItem[];
}

/** The agent's todo list during a turn. */
export interface Plan {
	title: string;
	done: number;
	total: number;
	phases: PlanPhase[];
}

export type Sender = "agent" | "owner";

export type Kind = "text" | "image" | "video" | "audio" | "speech" | "voice" | "document" | "album";

/** How a message's text is shown. */
export type TextFormat = "plain" | "markdown" | "question" | "progress" | "styled";

export type Outcome = "accepted" | "rejected";

/** What became of an owner prompt the agent accepted. */
export type Receipt = "waiting" | "read" | "dropped";

/** The sounds an agent's alert can make. */
export type AlertSound = "ping" | "chime" | "bell" | "alarm";

export type TimerState = "running" | "done" | "cancelled";

/** A countdown an agent set: the alert it ends with sounds at `ends_ms`. */
export interface Timer {
	/** The alert's ID, which `timer` requests name. */
	id: string;
	ends_ms: number;
	state: TimerState;
}

/** A link to another agent's chat, or to one final reply in it. */
export interface Ref {
	/** The link as the text has it. */
	link: string;
	/** The app chat of that conversation, when there is one. */
	topic?: string;
	/** The reply's anchor, for a link to one reply. */
	anchor?: string;
}

export type OriginKind = "agent" | "worker" | "schedule" | "dictation" | "person";

export type OriginViaKind = "app" | "chooser" | "agent" | "dictation" | "schedule";

/**
 * What of a person's sent a prompt: their app or chooser, dictation, a
 * schedule, or one of their agents, named.
 */
export interface OriginVia {
	kind: OriginViaKind;
	/** The agent's title, for `agent`. */
	name?: string;
}

/** Who sent an owner-side message in the owner's place. */
export interface Origin {
	kind: OriginKind;
	/**
	 * What to call the sender: "Team update", the sending agent's title,
	 * or the schedule's ID.
	 */
	name?: string;
	/** The sending agent's chat, when it has one. */
	topic?: string;
	/**
	 * For a `person`: what of theirs sent it, as their worker says; shown,
	 * never trusted for rights.
	 */
	via?: OriginVia;
}

/** A spoken note on a marked send, or its spoken text. */
export interface Spoken {
	/** The mark it is the note of; absent for the message's own text. */
	mark?: number;
	/** The recording, live only: `fetch` serves it until the plugin restarts. */
	blob?: BlobRef;
	/** What it said, once transcribed and sent. */
	transcript?: string;
}

export interface Message {
	id: string;
	/** Absent for the root chat. */
	topic?: string;
	from: Sender;
	ts: number;
	kind: Kind;
	text: string;
	format: TextFormat;
	bold?: [number, number][];
	/** Each separate agent response of a running turn, in order. */
	responses?: string[];
	/** Which `responses` are the agent's thinking, by index, ascending. */
	thinking?: number[];
	plan?: Plan;
	footer?: Styled;
	buttons?: Button[][];
	question?: Question;
	/** The answer the agent took, on its receipt. */
	answered?: Answered;
	/** The agent waits for a typed reply to this message. */
	reply_prompt?: boolean;
	reply_to?: string;
	blobs?: BlobRef[];
	client_id?: string;
	outcome?: Outcome;
	/** Why the worker refused this owner message, on a `rejected` outcome. */
	reason?: string;
	/**
	 * Whether the agent has read an accepted owner prompt; absent when
	 * untracked or unknown.
	 */
	receipt?: Receipt;
	edited?: number;
	/** What an owner voice note said, once transcribed and submitted. */
	transcript?: string;
	/** The owner interrupted the agent's turn from the app after this message, the chat's newest then. */
	interrupted?: boolean;
	/** Read back from the agent's transcript: never unread, and a live copy wins. */
	history?: boolean;
	/** Web links in the text, in order and without repeats. */
	links?: string[];
	/**
	 * Content keys: a history message sharing one with a live message is
	 * the same message.
	 */
	same?: string[];
	/**
	 * An agent's alert: clients play this sound when the message arrives
	 * live, even with notifications muted.
	 */
	alert?: AlertSound;
	/** The title of the page an owner message was sent from. */
	page?: string;
	/**
	 * An agent's timer: a countdown to an alert, edited when it rings or
	 * is cancelled.
	 */
	timer?: Timer;
	/**
	 * The reply's reference anchor, on the first message of each agent final
	 * reply: what `muxscope://conversation/HASH/reply/ANCHOR` names.
	 */
	anchor?: string;
	/**
	 * The `muxscope://conversation/…` links in the text, in order and
	 * without repeats.
	 */
	refs?: Ref[];
	/**
	 * Who sent an owner-side message the owner did not; absent when the
	 * owner sent it, or it is unknown.
	 */
	origin?: Origin;
	/**
	 * The message's revision: 0 when sent, greater with each change, and
	 * greater across restarts. A `progress` event applies to the revision
	 * it names as its `base`.
	 */
	rev?: number;
	/** The owner's marks on the media of the message replied to. */
	marks?: Mark[];
	/**
	 * The media `marks` name, in first-mark order: drawn with the marks,
	 * never in the gallery.
	 */
	marked?: BlobRef[];
	/**
	 * The owner's voice in a marked send: one per spoken mark note, and one
	 * without `mark` for the message's own text.
	 */
	spoken?: Spoken[];
}

/**
 * A running turn's change that only touches its end, sent instead of a full
 * `edit`: the responses from `from` on are replaced by `responses`, with
 * their content keys in `same`. It applies to a held copy whose `rev` is
 * `base` and makes it `rev`; any other copy asks for the message with
 * `get_message`.
 */
export interface ProgressDelta {
	/** Absent for the root chat. */
	topic?: string;
	id: string;
	base: number;
	rev: number;
	/** The index of the first response replaced; the count when only appending. */
	from: number;
	responses: string[];
	/** The content keys of `responses`, one each. */
	same: string[];
	/** Every response that is thinking, by index, ascending. */
	thinking?: number[];
	/**
	 * The plan and footer stay as they were; otherwise they are as given,
	 * absent being none.
	 */
	plan_unchanged?: boolean;
	plan?: Plan;
	footer?: Styled;
	/** The message's web links and references after the change, in full. */
	links?: string[];
	refs?: Ref[];
	edited: number;
}

/**
 * A client's request for a message's current copy, when a `progress` event
 * does not apply to the copy it holds.
 */
export interface GetMessage {
	/** Absent for the root chat. */
	topic?: string;
	id: string;
}

/**
 * The reply to `get_message`, to that connection alone and without `seq`:
 * the message as it is now, absent when the server no longer holds it.
 */
export interface MessageCopy {
	/** Absent for the root chat. */
	topic?: string;
	id: string;
	message?: Message;
}

/** Whether a project machine can be reached (docs/machines.md). */
export type MachineState = "running" | "stopped" | "unreachable" | "unavailable";

/** The project machine an agent runs in; absent for the computer's own. */
export interface AgentMachine {
	name: string;
	state: MachineState;
}

export interface Group {
	id: string;
	name: string;
	/** A project another person shares: their display name. */
	shared_by?: string;
	/** The project's machine, when it is a container project. */
	machine?: AgentMachine;
}

/** Whether another person's worker answers. */
export type PeerState = "linked" | "unreachable";

/** A project another person shares with this one, in full. */
export interface SharedFrom {
	/** The sharer's display name. */
	by: string;
	state: PeerState;
}

/** Someone this person shares the project with. */
export interface ShareTo {
	id: string;
	/** Their display name. */
	name: string;
}

/** A share this person gave (`shares` `list`). */
export interface Share {
	id: string;
	/** The container project shared. */
	project: string;
	/** The person's name and display name. */
	person: string;
	name: string;
	created_ms: number;
}

/** A share another person gave this one. */
export interface ReceivedShare {
	id: string;
	project: string;
	/** The shared project's group here. */
	group?: string;
	/** The sharer's display name. */
	by: string;
	/** The sharer's person name, which `canvas_color` takes with the project. */
	person: string;
	state: PeerState;
}

/** `shares` `list` and the `shares` event. */
export interface Shares {
	given: Share[];
	received: ReceivedShare[];
}

/** A person on this computer: an instance, or the admin. */
export interface Person {
	/** Their name on this computer; what shares name. */
	name: string;
	display_name: string;
	admin: boolean;
	/** This device's own person. */
	me: boolean;
	state: PeerState;
}

export type JobKind = "instance_add" | "instance_update" | "instance_remove" | "project_create" | "project_remove" | "machine_recreate";

export type JobState = "running" | "done" | "failed";

/** A new instance's pairing code, to hand over. */
export interface Pairing {
	code: string;
	/** What the QR code holds. */
	qr: string;
	web_url: string;
	expires_ms: number;
}

/**
 * A slow step's job: an instance or a container project being made,
 * updated, or removed.
 */
export interface Job {
	id: string;
	kind: JobKind;
	/**
	 * The person whose instance it acts in; none for the admin's own
	 * machine, such as an instance being added.
	 */
	instance?: string;
	/** The instance or project it makes or removes. */
	target: string;
	/**
	 * The step it is on, or ended on; one of `steps`. None until the
	 * first step starts.
	 */
	step?: string;
	steps: string[];
	/** Each of `steps` in words, as this job means it. */
	labels?: string[];
	/** `step` in words, or "Starting" before the first. */
	step_label?: string;
	state: JobState;
	/** Why it failed: the step's command and output, for people. */
	error?: string;
	started_ms: number;
	ended_ms?: number;
	/**
	 * An added person's first pairing code, on their `instance_add` once
	 * done and their Muxscope linked; `pair` makes a new one.
	 */
	pairing?: Pairing;
}

export interface InstanceProject {
	name: string;
	machine?: AgentMachine;
	/**
	 * Its machine runs on an image an earlier install built: true until it
	 * is recreated, which an update does only for a stopped one.
	 */
	old_image?: boolean;
}

/**
 * Where the Tailscale plugin serves an instance: by port, and at its own
 * name once a tailnet admin approved it.
 */
export interface InstanceAddress {
	/**
	 * `answering` (at its name), `waiting` (for approval), `unavailable`
	 * (its name cannot be served), or `off` (by port only).
	 */
	state: string;
	/** `svc:muxscope-NAME`. */
	service?: string;
	/** The address in use. */
	web_url?: string;
	port_web_url?: string;
	service_web_url?: string;
	/**
	 * A sentence to show as is: the address, or the one step the owner
	 * takes for an approval.
	 */
	note: string;
	/**
	 * While it waits: the tailnet policy that approves every current name
	 * at once, to show as code.
	 */
	policy?: string;
}

/**
 * A symbol from the fixed set (`code`, `git`, `cloud`, `key`, `mic`,
 * `sparkles`, `server`, `person`, `box`; any other is drawn as `box`), or a
 * small PNG or SVG data URL.
 */
export interface ProviderIcon {
	symbol?: string;
	image?: string;
}

/**
 * How to connect: `device_code` (show `code`, open `url`), `open_url`, or
 * `secret` (a field labelled `label`, sent with `submit`).
 */
export interface ProviderFlow {
	kind: string;
	code?: string;
	url?: string;
	expires_ms?: number;
	label?: string;
	placeholder?: string;
	help_url?: string;
}

export interface ProviderState {
	/**
	 * `not_connected`, `connecting`, `connected`, `error`, `shared`, `off`,
	 * `unavailable`, or one a newer client knows.
	 */
	status: string;
	/** The account's name only. */
	account?: string;
	detail?: string;
	/** While `connecting`. */
	flow?: ProviderFlow;
}

/**
 * What a provider serves: `project_source` (New project lists its items,
 * `label`), `git_host` (`hosts`), or a kind a newer client knows.
 */
export interface ProviderOffer {
	kind: string;
	label?: string;
	hosts?: string[];
}

/**
 * One row beneath a provider: grouped by `subtitle`, with a switch from
 * `share`/`unshare` and "Share with everyone" from `share_all`/`unshare_all`
 * (locked on while `everyone`). Clients skip actions they do not know and
 * show an unknown `status` as its `detail`. With `reload`, turning it on asks
 * whether to reload the person's running conversations now.
 */
export interface ProviderEntry {
	id: string;
	title: string;
	subtitle?: string;
	/** `shared`, `off`, `unavailable`, `own` (theirs wins), or one a newer client knows. */
	status: string;
	detail?: string;
	everyone?: boolean;
	reload?: boolean;
	actions: string[];
}

/**
 * Something a person can connect or is given (docs/app-protocol.md,
 * "Providers"), rendered from this data alone. Clients skip offer kinds,
 * actions, and flow kinds they do not know, and show an unknown status as
 * its `detail`.
 */
export interface Provider {
	id: string;
	name: string;
	description?: string;
	icon: ProviderIcon;
	/** `own`: this person connects it; `admin`: the admin gives it. */
	origin: string;
	state: ProviderState;
	/**
	 * What a device may do now: `connect`, `disconnect`, `cancel`, `submit`,
	 * `share`, `unshare`, or ones a newer client knows.
	 */
	actions: string[];
	offers: ProviderOffer[];
	/** Rows beneath it, such as each skill and MCP server the admin may share. */
	items?: ProviderEntry[];
	/** Turning it off (`unshare`) asks first, with this sentence. */
	confirm_off?: string;
}

/** One person, as the admin's People screen lists it. */
export interface Instance {
	name: string;
	display_name: string;
	port: number;
	/** Their web client's address. */
	web_url: string;
	/** `ready`, `incomplete: STEP`, or `removing: STEP`. */
	state: string;
	worker_running: boolean;
	endpoint_up: boolean;
	/** Their installed Muxscope matches the admin's. */
	current: boolean;
	link: PeerState;
	/** Their projects' names and machines; never their chats. */
	projects: InstanceProject[];
	/** Their tailnet address, while the Tailscale plugin serves it. */
	address?: InstanceAddress;
	/**
	 * What the admin gives them (`origin: "admin"`, each with its switch,
	 * `share` or `unshare`), then their own providers' state, as their
	 * worker last said (`origin: "own"`, no actions).
	 */
	providers: Provider[];
}

/**
 * The People `instances` answer: each person's instance, and the picker of
 * what the admin shares with their own container projects (`name: "_machines"`).
 */
export interface InstancesResult {
	instances: Instance[];
	machines_shared?: Provider;
}

/** `providers` → `list`, and the `providers` event. */
export interface Providers {
	version: number;
	providers: Provider[];
}

/** One item of a project source, from `call` with action `list`. */
export interface ProviderItem {
	id: string;
	title: string;
	subtitle?: string;
	private?: boolean;
	updated_ms?: number;
	clone_url: string;
}

export type ContainerState = "running" | "stopped" | "unreachable" | "unavailable" | "absent";

/** How a container project began. */
export type ContainerOrigin = "existing" | "new" | "clone";

/** A container project (`projects` `list`). */
export interface ContainerProject {
	name: string;
	state: ContainerState;
	/** The person's checkout it was cloned from. */
	repo: string;
	origin: ContainerOrigin;
	/** It runs the image the person's Muxscope builds now. */
	image_current: boolean;
	memory: string;
	/** Live agents in it. */
	agents: number;
	/** Its branches not yet fetched into `repo`. */
	unfetched?: string[];
	shares?: ShareTo[];
	error?: string;
}

export type ProxyPlugin = "running" | "unavailable";

export type RefreshState = "ok" | "running" | "failed";

export interface LoginSource {
	/** The admin's login is there. */
	present: boolean;
	/** When its access token expires; Claude refreshes it. */
	expires_ms?: number;
	/** When the proxy last ran the admin's `claude auth status` to refresh it. */
	refreshed_ms?: number;
	refresh?: RefreshState;
}

export type LoginTargetKind = "machine" | "instance";

export type LoginTargetState = "waiting" | "ready" | "active" | "refused" | "error";

/** A machine, or an instance's host Claude, served on a socket of its own. */
export interface LoginTarget {
	/** `machine:NAME`, `instance:NAME`, or `instance:NAME/machine:NAME`. */
	id: string;
	kind: LoginTargetKind;
	instance?: string;
	machine?: string;
	state: LoginTargetState;
	last_used_ms?: number;
	/** Since the proxy started. */
	requests: number;
	input_tokens: number;
	output_tokens: number;
	/** Why it is `error`. */
	error?: string;
}

/**
 * The admin's Claude proxy (`claude_login`, CONTRACT-proxy.md): the login's
 * expiry and each target's state and use, never a token.
 */
export interface ClaudeLogin {
	plugin: ProxyPlugin;
	/** The admin's login as the proxy reads it; `None` while it is not running. */
	source?: LoginSource;
	targets: LoginTarget[];
}

/**
 * The `muxscope.toml` that declares an agent: always running, paused by a
 * stop, failed after a crash loop until the owner starts it.
 */
export interface Declared {
	/** The project folder. */
	folder: string;
	/** Its id in the file. */
	id: string;
	paused: boolean;
	/** Why it failed: `crash_loop` or `start_uncertain`. */
	failed?: string;
}

export type ProjectFileState = "untrusted" | "invalid" | "missing" | "trusted";

export type DeclaredState = "running" | "starting" | "waiting" | "paused" | "failed" | "superseded" | "awaiting_approval" | "untrusted";

/** One agent a project file declares. */
export interface DeclaredAgent {
	id: string;
	name?: string;
	state: DeclaredState;
	reason?: string;
	conversation_key?: string;
	/** The id of its declared manager in the same file; absent at the top. */
	manager?: string;
	provider: string;
	model?: string;
	effort?: string;
	/** It leads a team. */
	manages?: boolean;
}

/**
 * A schedule a project file declares: when it runs and what it starts,
 * never its prompt.
 */
export interface FileSchedule {
	/** Its id in the file. */
	id: string;
	cron?: string;
	at?: string;
	timezone?: string;
	/**
	 * The declared agent it prompts; absent when it starts `provider` in
	 * `cwd`, new each run or, with `reuse`, its first run's conversation.
	 */
	agent?: string;
	provider: string;
	reuse?: boolean;
	/**
	 * The folder it starts in, absolute: the file's `cwd` resolved inside
	 * the project folder. Absent when it prompts a declared agent.
	 */
	cwd?: string;
}

/** An agent or schedule a trusted project file added, waiting for approval. */
export interface PendingItem {
	/** `agent` or `schedule`. */
	kind: string;
	id: string;
	/** What approving it starts: the agent, or the schedule. */
	agent?: DeclaredAgent;
	schedule?: FileSchedule;
}

/** A project's `muxscope.toml`, as `project_files` lists it. */
export interface ProjectFile {
	folder: string;
	project: string;
	/**
	 * The file's content hash, which `trust_project` and
	 * `approve_project_item` take back as what the owner was shown.
	 */
	hash?: string;
	state: ProjectFileState;
	/**
	 * Whether its folder is trusted. A file that does not check is
	 * `untrusted` with an `error` in an untrusted folder, which nobody can
	 * trust until it checks, and `invalid` in a trusted one, which the owner
	 * can untrust; `missing` is always trusted. Offer Trust only when it is
	 * false and there is no `error`, and Untrust only when it is true.
	 */
	trusted?: boolean;
	/** Why it is invalid. */
	error?: string;
	/** Its agents; the overview leaves them out. */
	agents?: DeclaredAgent[];
	/**
	 * Its schedules: the file's as `hash` names it when it checks, else
	 * those in effect.
	 */
	schedules?: FileSchedule[];
	/**
	 * Agents and schedules added to the trusted file since it was trusted:
	 * none runs until the owner approves it (`approve_project_item`).
	 */
	pending?: PendingItem[];
}

/** What an agent is doing, from the router's leading status symbol. */
export type TopicState = "approval" | "question" | "running" | "idle" | "starting" | "unknown" | "exited";

/** A chat's picture: exactly one of an emoji or an image. */
export interface Avatar {
	emoji?: string;
	/** A blob ID `fetch` returns: a square JPEG, PNG, or WebP. */
	image?: string;
}

/** One tool call, as Claude Code shows it: `⏺ Bash(cargo test)`. */
export interface ToolCall {
	name: string;
	/** Its most telling input, shortened to one line. */
	detail?: string;
	/** Its result arrived: no call is open, and this was the turn's newest. */
	done?: boolean;
}

/** A page pinned to a chat, as its file now is. */
export interface Pin {
	/**
	 * The page's file name without `.html`; it stays the same as the agent
	 * rewrites the page.
	 */
	page: string;
	/** The page's `<title>`, or its file name made readable. */
	title: string;
	/** The blob ID `fetch` returns the page's current content for. */
	blob: string;
}

/** An agent chat. */
export interface Topic {
	id: string;
	/** The agent's name, without status symbols, icons, or the project. */
	title: string;
	state: TopicState;
	group?: string;
	master: boolean;
	/** The agent manages a team: the chats whose `managers` name it. */
	manager: boolean;
	/** The chats of the managers whose teams this agent is in, oldest first. */
	managers?: string[];
	/** The newest message read on any device. */
	read: string;
	created_ms: number;
	/** The picture the owner chose, shown in place of the chat's initials. */
	avatar?: Avatar;
	/**
	 * The tool calls the running agent has started and not yet finished,
	 * oldest first, or with none open the turn's newest, done: live state,
	 * never history.
	 */
	tools?: ToolCall[];
	/** The pages pinned to this chat, in the order they were pinned. */
	pins?: Pin[];
	/** The agent is muted: its chat notifies no one, but for its alerts. */
	muted: boolean;
	/** The owner keeps the conversation: auto-delete never removes it. */
	kept: boolean;
	/**
	 * It goes once idle for the server's `ephemeral_after_ms`; its
	 * `deletes_ms`, live or stopped, is when, while it stays idle.
	 */
	ephemeral: boolean;
	/**
	 * Its session reloads for new tools the admin shared once it is idle;
	 * live state, never history.
	 */
	reload_pending: boolean;
	/**
	 * When auto-delete will remove this stopped conversation; absent while
	 * it is live, kept, otherwise exempt, or auto-delete is off.
	 */
	deletes_ms?: number;
	/** The project machine the agent runs in; absent for the computer's own. */
	machine?: AgentMachine;
	/** The project file that declares the agent; absent for any other. */
	declared?: Declared;
	/** Another person shares this chat; absent for one's own. */
	shared?: SharedFrom;
	/** Who this chat is shared with. */
	shares?: ShareTo[];
}

export interface QueueItem {
	id: string;
	text: string;
}

/** An agent chat's messages waiting for the end of the agent's turn. */
export interface Queue {
	topic: string;
	items: QueueItem[];
	/** The item handed to the agent whose turn is still going. */
	sending?: string;
	/** A refused message stopped the queue until the owner resumes it. */
	paused: boolean;
}

/** What the server offers this device. */
export interface Features {
	personal_hub: boolean;
	/** Replies can be read aloud. */
	narration: boolean;
	/** Replies are rewritten for listening, so clients send them whole. */
	narration_rewrite: boolean;
	/** Voice can be transcribed, which spoken marks need. */
	transcription?: boolean;
	/**
	 * The most voice one send carries, in seconds: one note, or all of a
	 * marked send's clips together. Clients stop recording there and send.
	 */
	voice_max_seconds: number;
	/**
	 * The VAPID public key (base64url) a browser subscribes to Web Push
	 * with; absent while Web Push is off.
	 */
	web_push_key?: string;
	/** This device's person is the admin: it manages instances (People). */
	admin?: boolean;
	/**
	 * The providers layer's version (Settings → Connections, project
	 * sources); absent from a server without it.
	 */
	providers?: number;
	/**
	 * The project the Master runs in: the apps list it as no project, as the
	 * Master's own row stands for it. Absent without a Master.
	 */
	master_project?: string;
}

/** The full state, sent when a device cannot resume from its cursor. */
export interface Snapshot {
	epoch: string;
	seq: number;
	device: string;
	features: Features;
	groups: Group[];
	topics: Topic[];
	messages: Message[];
	root_read: string;
	queues: Queue[];
}

/** A resumed connection; missed events follow. */
export interface Welcome {
	epoch: string;
	seq: number;
	device: string;
	features: Features;
}

/** A conversation from Muxscope's activity history. */
export interface HistoryEntry {
	/** A handle valid until the server lists history again. */
	id: string;
	title: string;
	provider: string;
	project: string;
	state: TopicState;
	updated_ms: number;
	/** The app chat of this conversation, when it has one. */
	topic?: string;
	/** Muxscope's identity for the conversation, which notification links hash. */
	conversation_key: string;
	/** The owner keeps the conversation: auto-delete never removes it. */
	kept: boolean;
	/**
	 * It goes once idle for the server's `ephemeral_after_ms`; its
	 * `deletes_ms`, live or stopped, is when, while it stays idle.
	 */
	ephemeral: boolean;
	/** When auto-delete will remove this stopped conversation. */
	deletes_ms?: number;
	/** The project machine the agent runs in; absent for the computer's own. */
	machine?: AgentMachine;
	/** The project file that declares the agent. */
	declared?: Declared;
	/** Another person shares this conversation. */
	shared?: SharedFrom;
}

/**
 * A project a new agent can start in. `projects` lists them most recently
 * used first, as the chooser ranks them.
 */
export interface Project {
	name: string;
	cwd: string;
}

/** A model and effort; `None` leaves the provider's own default. */
export interface LaunchChoice {
	model?: string;
	effort?: string;
}

/**
 * What a new agent of one provider can run with: suggested models (any
 * other may be typed), its efforts lowest first (none for OpenCode), and
 * what the agents a manager creates run with unless it names its own.
 */
export interface LaunchProvider {
	provider: string;
	models: string[];
	efforts: string[];
	team: LaunchChoice;
}

/**
 * `agents team_choices` and `set_team_choice`: what the agents a manager
 * creates run with, by provider, unless its create names its own; a part
 * left out is that provider's `team` in `options`.
 */
export interface TeamChoices {
	choices: Record<string, LaunchChoice>;
}

/** What an owner's attachment is. */
export type UploadKind = "photo" | "voice" | "document" | "video";

/**
 * A photo, voice note, document, or video a request carries, as `agents
 * create` takes them; `send`'s are these with `marks`.
 */
export interface Upload {
	kind: UploadKind;
	mime: string;
	/** The file, base64; absent for an uploaded one. */
	data?: string;
	/** A video's or large document's complete upload (`upload_start`). */
	upload?: string;
	file_name?: string;
	/**
	 * A voice note's length in seconds, as the device measured it; the
	 * server measures it again.
	 */
	duration?: number;
}

/** Starts or resumes the upload of an owner's video or document. */
export interface UploadStart {
	/** The client's ID for it, unique on the device. */
	upload: string;
	/** `video` or `document`. */
	kind: UploadKind;
	mime: string;
	size: number;
	file_name?: string;
}

/** One piece of an upload, at the bytes the server holds so far. */
export interface UploadChunk {
	upload: string;
	offset: number;
	/** Base64, at most 4 MiB decoded. */
	data: string;
}

/** Removes an upload. */
export interface UploadCancel {
	upload: string;
}

/** Where an upload stands, the reply to `upload_start` and `upload_chunk`. */
export interface UploadStatus {
	upload: string;
	/** The bytes the server holds: the next chunk's offset. */
	received: number;
	size: number;
	/** The piece size to send. */
	chunk: number;
	/** Every byte arrived and the video was checked. */
	complete?: boolean;
	/** Why the server no longer holds it. */
	message?: string;
}

/** `agents create`'s reply, as far as clients read it. */
export interface CreatedAgent {
	/** Present once the agent's conversation is known. */
	conversation_key?: string;
	/**
	 * The new agent's chat, when it already exists; else find it by
	 * `conversation_key` once it appears.
	 */
	topic?: string;
	ephemeral?: boolean;
	/** The first message was sent; absent when there was none. */
	prompted?: boolean;
	/** Why the first message was not sent; the agent runs either way. */
	prompt_error?: string;
}

/**
 * `agents options`: the provider preselected for a new agent, and each
 * launchable provider's choices.
 */
export interface LaunchOptions {
	default_provider: string;
	/** How long an ephemeral conversation stays idle before it goes. */
	ephemeral_after_ms: number;
	providers: LaunchProvider[];
}

/** One message of an overview peek, as one plain paragraph. */
export interface OverviewMessage {
	/** The owner's prompt, not the agent's text. */
	owner: boolean;
	/** The agent's text between steps, not a final reply. */
	response: boolean;
	text: string;
	ts_ms: number;
}

export interface OverviewAgent {
	/** An ended conversation's history handle, which `resume` takes. */
	id: string;
	title: string;
	provider: string;
	project: string;
	state: TopicState;
	/** What it is doing or asks, when the provider says. */
	detail: string;
	updated_ms: number;
	/** Its app chat, when it has one. */
	topic?: string;
	conversation_key: string;
	/** The owner keeps the conversation: auto-delete never removes it. */
	kept: boolean;
	/**
	 * It goes once idle for the server's `ephemeral_after_ms`; its
	 * `deletes_ms`, live or stopped, is when, while it stays idle.
	 */
	ephemeral: boolean;
	/** When auto-delete will remove this stopped conversation. */
	deletes_ms?: number;
	/** The project machine the agent runs in; absent for the computer's own. */
	machine?: AgentMachine;
	/** The project file that declares the agent. */
	declared?: Declared;
	/** Another person shares this conversation. */
	shared?: SharedFrom;
	/**
	 * A live agent's newest prompts, replies, and in-between text, oldest
	 * first, when it has a transcript.
	 */
	peek?: OverviewMessage[];
}

export interface OverviewProject {
	name: string;
	attention: number;
	running: number;
	ready: number;
	/**
	 * Another person's project shared with the owner: their name, apart
	 * from a project of the owner's own of the same name.
	 */
	person?: string;
	/** That person's display name. */
	shared_by?: string;
}

/** Why a schedule needs attention. */
export type ScheduleProblem = "failed" | "uncertain" | "recovery";

export interface OverviewSchedule {
	id: string;
	provider: string;
	project: string;
	/** The prompt's first line. */
	prompt: string;
	/** A personal hub reminder. */
	reminder: boolean;
	/** From a project's `muxscope.toml`: read-only but for pause and run now. */
	file?: boolean;
	next_ms?: number;
	problem?: ScheduleProblem;
	at_ms?: number;
}

export interface OverviewSchedules {
	available: boolean;
	worker_running: boolean;
	/** Paused schedules, which never appear among the next runs. */
	paused: number;
	/** The soonest first. */
	next: OverviewSchedule[];
	problems: OverviewSchedule[];
}

export interface OverviewTask {
	id: string;
	title: string;
	project?: string;
	due_ms?: number;
	all_day: boolean;
	deadline: boolean;
	overdue: boolean;
}

export interface OverviewTasks {
	/** Off or unreadable: no items, never a partial list. */
	available: boolean;
	timezone: string;
	/** Captures still waiting for the Master. */
	pending: number;
	/** Overdue, due, or starting by the end of today; overdue first. */
	items: OverviewTask[];
}

/**
 * The dashboard: agents by what they need, conversations that ended in the
 * last day, the next scheduled runs, and today's personal tasks.
 */
export interface Overview {
	as_of_ms: number;
	/** A question or an approval, the longest waiting first. */
	attention: OverviewAgent[];
	/** The most recent first. */
	running: OverviewAgent[];
	/** Waiting for a prompt, the most recent first. */
	ready: OverviewAgent[];
	/** Exited in the last day, the newest first. */
	ended: OverviewAgent[];
	projects: OverviewProject[];
	schedules: OverviewSchedules;
	tasks: OverviewTasks;
	/** Project files waiting for trust or invalid. */
	project_files?: ProjectFile[];
}

export interface CanvasWindow {
	/**
	 * What `canvas_move` takes: the conversation, or the process before
	 * its provider names one.
	 */
	key: string;
	title: string;
	provider: string;
	project: string;
	state: TopicState;
	detail: string;
	updated_ms: number;
	/** Its app chat, when it has one. */
	topic?: string;
	conversation_key: string;
	/**
	 * The `key` of the window whose agent launched this one, or of the
	 * note for the schedule that did.
	 */
	parent?: string;
	x: number;
	y: number;
	w: number;
	h: number;
	/**
	 * It runs in a terminal whose screen `screens` sends; otherwise show
	 * its `peek`.
	 */
	terminal: boolean;
	/**
	 * An ended conversation: one that started a live window, or any, when
	 * the client asked for them.
	 */
	exited?: boolean;
	/** The owner keeps the conversation: auto-delete never removes it. */
	kept: boolean;
	/**
	 * It goes once idle for the server's `ephemeral_after_ms`; its
	 * `deletes_ms`, live or stopped, is when, while it stays idle.
	 */
	ephemeral: boolean;
	/** When auto-delete will remove this stopped conversation. */
	deletes_ms?: number;
	/** The project machine the agent runs in; absent for the computer's own. */
	machine?: AgentMachine;
	peek?: OverviewMessage[];
	/** Another person shares this agent; its frame is their project's. */
	shared?: SharedFrom;
}

/** What a project's frame shows: its most urgent window. */
export type FrameState = "attention" | "running" | "ready" | "unknown";

/** A project's frame: its windows' bounds, with room for its header. */
export interface CanvasFrame {
	project: string;
	state: FrameState;
	/** The project's own color, 0 to 11: hue `45 + 30 × color` degrees. */
	color: number;
	/** The project of the frame above it in the board's tree. */
	parent?: string;
	x: number;
	y: number;
	w: number;
	h: number;
	/**
	 * Another person's project shared with the owner: their name, which
	 * `canvas_color` takes with the project, apart from a same-named one.
	 */
	person?: string;
	/** That person's display name. */
	shared_by?: string;
}

export type NoteKind = "schedule";

/**
 * A note on the board for what started agents: a schedule. It sits in the
 * frame of the agents it started, above them; their `parent` is its `key`.
 */
export interface CanvasNote {
	key: string;
	kind: NoteKind;
	/** The schedule's id, which the schedule screens open. */
	id: string;
	title: string;
	detail: string;
	project: string;
	x: number;
	y: number;
	w: number;
	h: number;
}

/** A project's own colour, as `canvas_color` set it or the board gave it. */
export interface CanvasColor {
	project: string;
	/** Another person's shared project: their name, as on its frame. */
	person?: string;
	/** 0 to 11: hue `45 + 30 × color` degrees. */
	color: number;
}

/**
 * The canvas: every live agent as a window on a board, in one frame per
 * project. Positions and sizes are in terminal cells.
 */
export interface Canvas {
	as_of_ms: number;
	windows: CanvasWindow[];
	frames: CanvasFrame[];
	/** What started windows besides the owner and other agents. */
	notes?: CanvasNote[];
	/**
	 * Every project colour the server keeps, frame or not, so lists colour
	 * projects with no live agent.
	 */
	colors?: CanvasColor[];
}

export interface CanvasMove {
	key: string;
	x: number;
	y: number;
}

/**
 * A window's height on this client's board, in rows: in Chat view, its
 * title bar and its whole latest exchange at 80 columns.
 */
export interface CanvasSize {
	key: string;
	h: number;
}

/**
 * Text in one style. A color is `"0"` to `"15"`, the client's terminal
 * palette, or `"#rrggbb"`.
 */
export interface ScreenRun {
	t: string;
	fg?: string;
	bg?: string;
	/** Bold. */
	b?: boolean;
	/** Dim. */
	d?: boolean;
	/** Italic. */
	i?: boolean;
	/** Underlined. */
	u?: boolean;
	/** Inverse: foreground and background swapped. */
	v?: boolean;
}

/** A chat's terminal screen, as `screens` sends it. */
export interface Screen {
	topic: string;
	/** Changes whenever the screen does. */
	hash?: string;
	cols?: number;
	rows?: number;
	/** Absent when `hash` is the one the client sent. */
	lines?: ScreenRun[][];
	/** `no_terminal`, `not_live`, or `error`, when there is no screen. */
	unavailable?: string;
}

/**
 * Why the worker refused a request about a project machine, before
 * anything reached it: `send_failed` and `*_result` carry it as `reason`
 * beside a `message` for people.
 */
export type Refusal = "machine_stopped" | "machine_unreachable" | "machine_unavailable" | "machine_unsupported" | "machine_busy" | "share_none" | "sharer_only" | "share_revoked" | "peer_unreachable" | "peer_unsupported" | "not_container" | "not_git" | "admin_only";

