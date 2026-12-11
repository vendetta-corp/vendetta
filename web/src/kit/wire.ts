// Generated from crates/app-wire/src/lib.rs by its wire_types_are_current test; do not edit.
/**
 * A button that confirms something irreversible, or backs out; or a
 * question's Other / custom or note, which also makes the composer reply to
 * its card: the reply is that answer.
 */
export type ButtonRole = "destructive" | "cancel" | "reply";

export interface Button {
	text: string;
	data: string;
	role?: ButtonRole;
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

/**
 * The owner's note on a plugin page's node (docs/app-protocol.md, "Page
 * marks"): a line or range of its `lines`, from 0, or the node itself.
 */
export interface PageMark {
	number: number;
	plugin: string;
	page: string;
	node: string;
	line?: number;
	end_line?: number;
	note: string;
}

/** A page mark as a message shows it: what it is on, in the plugin's words. */
export interface PageMarkShown {
	number: number;
	plugin: string;
	page: string;
	item: string;
	/** The lines' labels, such as `new 42 to new 44`; absent for the node. */
	where?: string;
	note: string;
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

export type AnswerBy = "now" | "message" | "no_longer";

export type UnanswerableReason = "exited" | "restarted" | "vendetta_restarted" | "closed" | "answered" | "unreachable";

/** How an approval or question can be answered from here, and why not. */
export interface Answerable {
	by: AnswerBy;
	reason?: UnanswerableReason;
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
	/** How it can be answered from here. */
	answerable?: Answerable;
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

/** How the owner's answer to a permission dialog ended. */
export type ApprovalDecision = "allowed" | "denied" | "closed";

/**
 * A provider's permission dialog, on the message holding its Allow and
 * Deny buttons: the call it asks about, and how it ended.
 */
export interface Approval {
	/** The tool, as the provider names it: `Bash`, `Edit`. */
	tool: string;
	/** What the call is for, in the agent's words. */
	title?: string;
	/** The command, URL, pattern, or other argument it acts on. */
	code?: string;
	/** The file an edit, write, or read touches. */
	path?: string;
	/** The text an edit replaces. */
	old?: string;
	/** An edit's replacement, or what a write puts in the file. */
	new?: string;
	/** Why the provider asks. */
	reason?: string;
	/** Absent while the dialog is open. */
	decision?: ApprovalDecision;
	/** How it can be answered from here. */
	answerable?: Answerable;
}

/** What an ask wants the owner to type. */
export interface SecretAsk {
	/** The agent's words, such as "GitHub 2FA code": shown as its own. */
	label: string;
	/** The page a browser tool types it into, `https://HOST`. */
	origin?: string;
}

/** One change a config confirmation applies, in the server's words. */
export interface SecretChange {
	title: string;
	detail: string;
}

/**
 * What a confirmation applies: config's secrets, or what agents may do in
 * the owner's place.
 */
export interface SecretConfirm {
	/** What the card names after "asks you to confirm", in the server's words. */
	title: string;
	changes: SecretChange[];
}

/** The agent that asks. */
export interface SecretRequester {
	/** The agent's title. */
	name: string;
	provider?: string;
	project?: string;
	/** The container sandbox the agent runs in. */
	sandbox?: string;
	/** The person whose agent it is, for a vault the admin shares. */
	person?: string;
}

/** An item a read asks for, as its password manager describes it. */
export interface SecretItem {
	/** `SCHEME://VAULT/ITEM/FIELD`. */
	reference: string;
	/** The password manager as the owner knows it: "Proton Pass". */
	provider: string;
	vault: string;
	title: string;
	/** `login`, `note`, `card`, `ssh_key`, `custom`, or the provider's own. */
	kind: string;
	field: string;
}

/** A vault a save may go to. */
export interface SecretVault {
	id: string;
	name: string;
}

/** What a save writes, and where. */
export interface SecretSave {
	provider: string;
	/** The new item's title. */
	title: string;
	/** The fields it writes, by name, such as `password`. */
	fields: string[];
	/** The vault the agent named, by ID: the picker's first choice. */
	vault: string;
	/** The vaults the owner may pick, the agent's first. */
	vaults: SecretVault[];
}

/** How long the owner's yes lasts. */
export type SecretScope = "session" | "once" | "project" | "always";

/** One way to allow, as a button. */
export interface SecretChoice {
	scope: SecretScope;
	/** As the server words it: "This session", "Once", "Project, 8 h", "Always". */
	label: string;
	data: string;
}

export type SecretState = "allowed" | "denied" | "expired" | "closed";

/** How a secret request ended. */
export interface SecretDecision {
	state: SecretState;
	/** An allowed request's scope, when known. */
	scope?: SecretScope;
	/** The vault an allowed save went to, by name. */
	vault?: string;
}

/**
 * What a secret request asks for: to read items, to save a new one, a
 * value the owner types, or to confirm config's secrets or what agents may
 * do in the owner's place.
 */
export type SecretAccess = "read" | "save" | "ask" | "confirm";

/**
 * An agent's request for a password manager's secret, on the message
 * holding its buttons. Never a value.
 */
export interface SecretCard {
	/** The worker's request ID. */
	request: string;
	access: SecretAccess;
	requester: SecretRequester;
	/** What a read asks for. */
	items?: SecretItem[];
	/** What a save writes. */
	save?: SecretSave;
	/** What an ask wants typed: its choice's press carries `value`. */
	ask?: SecretAsk;
	/** What a confirmation applies. */
	confirm?: SecretConfirm;
	/** The agent's words, untrusted: shown as plain text, marked as its own. */
	reason?: string;
	/**
	 * The command it will run, cut to 200 characters; the agent's words too.
	 * Only while open: the settling edit drops it.
	 */
	command?: string;
	/** When it expires undecided. */
	expires_ms: number;
	/** The ways to allow, the first the default. */
	choices: SecretChoice[];
	/** Deny's button. */
	deny: string;
	/** Absent while open. */
	decision?: SecretDecision;
}

export type PlanStatus = "pending" | "active" | "done" | "blocked" | "abandoned";

/** A link to another agent's chat, or to one final reply in it. */
export interface Ref {
	/** The link as the text has it. */
	link: string;
	/** The app chat of that conversation, when there is one. */
	topic?: string;
	/** The reply's anchor, for a link to one reply. */
	anchor?: string;
}

export interface ProgressItem {
	/** Stable within its plan while the item continues. */
	id: string;
	text: string;
	status: PlanStatus;
	/** Who does it: the reference as `refs` lists one. */
	link?: Ref;
	/** The change holding its work: `vendetta://page/diff/change-ID`. */
	change?: string;
}

export interface ProgressSummary {
	done: number;
	/** Every item but abandoned ones. */
	total: number;
	active: number;
	pending: number;
	blocked: number;
	abandoned: number;
	/** The first item in progress. */
	now?: ProgressItem;
	/** The first pending item after `now`, else the first pending one. */
	next?: ProgressItem;
	/** The last done item, in list order. */
	last_done?: ProgressItem;
}

export interface ProgressPhase {
	name: string;
	items: ProgressItem[];
}

/** An agent's plan as the strip and the card show it: its Progress. */
export interface Progress {
	/** New when a plan is created or replaced. */
	id: string;
	/** Grows with each change of this plan. */
	rev: number;
	summary: ProgressSummary;
	phases: ProgressPhase[];
}

export type ProgressChangeKind = "added" | "removed" | "pending" | "started" | "done" | "blocked" | "abandoned";

/** One change, as a short update shows it. */
export interface ProgressChange {
	kind: ProgressChangeKind;
	/** The item as it is now; as it was, for `removed`. */
	item: ProgressItem;
}

export interface ProgressUpdate {
	/** The plan it changed. */
	plan: string;
	/** In list order: status changes and additions, then removals. */
	changes: ProgressChange[];
	/** After the change. */
	done: number;
	total: number;
}

/**
 * A chat's Progress: one per chat with a plan in the snapshot's `progress`,
 * and the `agent_progress` event.
 */
export interface AgentProgress {
	topic: string;
	/** Absent when the plan was cleared or its conversation changed. */
	progress?: Progress;
}

/** On an owner message that replied to an item of the agent's Progress. */
export interface ProgressItemRef {
	plan: string;
	item: string;
	/** The item's text when the owner replied. */
	text: string;
}

/** The Progress item a `send` replies to: the plan's `id` and the item's. */
export interface ProgressItemTarget {
	plan: string;
	item: string;
}

export type Sender = "agent" | "owner";

export type Kind = "text" | "image" | "video" | "audio" | "speech" | "voice" | "document" | "album";

/** How a message's text is shown. */
export type TextFormat = "plain" | "markdown" | "question" | "progress" | "progress_card" | "progress_update" | "styled";

export type Outcome = "accepted" | "rejected";

/** What became of an owner prompt the agent accepted. */
export type Receipt = "waiting" | "read" | "dropped" | "cancelled";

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

export type OriginKind = "agent" | "worker" | "schedule" | "dictation" | "person" | "plugin" | "process";

export type OriginViaKind = "app" | "terminal" | "agent" | "dictation" | "schedule";

/**
 * What of a person's sent a prompt: their app or terminal, dictation, a
 * schedule, or one of their agents, named.
 */
export interface OriginVia {
	kind: OriginViaKind;
	/** The agent's title, for `agent`. */
	name?: string;
}

/**
 * Who sent an owner-side message in the owner's place, or what sounded a
 * root-chat alert or timer (`plugin` or `process`).
 */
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

/**
 * A person of a shared chat: their name on this host, what a note's
 * `mentions` name, and their display name.
 */
export interface NotePerson {
	name: string;
	display_name: string;
	/** This person, on a note's `by` or `mentions`. */
	me?: boolean;
}

/** A note between the people of a shared chat. */
export interface Note {
	by: NotePerson;
	mentions: NotePerson[];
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
	/** A `progress_card`'s plan. */
	progress?: Progress;
	/** A `progress_update`'s change. */
	progress_update?: ProgressUpdate;
	/** The Progress item an owner message replied to. */
	progress_item?: ProgressItemRef;
	buttons?: Button[][];
	question?: Question;
	/** The answer the agent took, on its receipt. */
	answered?: Answered;
	/** A permission dialog, on the message holding its buttons. */
	approval?: Approval;
	/** A request for a secret, on the message holding its buttons. */
	secret?: SecretCard;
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
	/** While it waits, the owner may cancel it: `press` with `data: "n:cancel"`. */
	cancellable?: boolean;
	edited?: number;
	/** What an owner voice note said, once transcribed and submitted. */
	transcript?: string;
	/** The owner interrupted the agent's turn from the app after this message, the chat's newest then. */
	interrupted?: boolean;
	/** Read back from the agent's transcript: never unread, and a live copy wins. */
	history?: boolean;
	/**
	 * A worker's note, such as an agent reloaded for new tools, or anything
	 * a muted agent's chat gets but an approval: a message that never
	 * pushes, counts as unread, or badges.
	 */
	quiet?: boolean;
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
	 * reply: what `vendetta://conversation/HASH/reply/ANCHOR` names.
	 */
	anchor?: string;
	/**
	 * The `vendetta://conversation/…` links in the text, in order and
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
	/** The owner's marks on lines of plugin pages, such as a diff. */
	page_marks?: PageMarkShown[];
	/**
	 * A note between the people of a shared chat, never the agent's: who
	 * wrote it and whom it mentions. Its message is `from` `owner`, with no
	 * delivery, receipt, or Resend.
	 */
	note?: Note;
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
	/** The message's web links and references after the change, in full. */
	links?: string[];
	refs?: Ref[];
	edited: number;
}

/**
 * The owner's Retry on a chat whose `history` is `failed`: the server reads
 * its history again at once. No reply; the topic's `history` says how it went.
 */
export interface RetryHistory {
	topic: string;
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

/** Whether a project sandbox can be reached (docs/sandboxes.md). */
export type SandboxState = "running" | "stopped" | "unreachable" | "unavailable" | "updating";

/** The project sandbox an agent runs in; absent for the host's own. */
export interface AgentSandbox {
	name: string;
	state: SandboxState;
}

export interface Group {
	id: string;
	name: string;
	/** A project another person shares: their display name. */
	shared_by?: string;
	/** The project's sandbox, when it is a sandbox project. */
	sandbox?: AgentSandbox;
	/**
	 * The project record this group is (`agents projects`' `id`), by which
	 * groups are keyed; absent for another person's shared project, whose
	 * ids are theirs.
	 */
	project_id?: string;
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
	/** The sandbox project shared. */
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

/** A person on this host: one the admin added, or the admin. */
export interface Person {
	/** Their name on this host; what shares name. */
	name: string;
	display_name: string;
	admin: boolean;
	/** This device's own person. */
	me: boolean;
	state: PeerState;
}

export type JobKind = "people_add" | "people_update" | "people_remove" | "project_create" | "project_clone" | "project_remove" | "sandbox_recreate" | "sandboxes_update" | "host_create" | "host_start" | "host_stop" | "host_update" | "host_destroy";

export type JobState = "running" | "done" | "failed";

/** `people` `connect`: how a person connects a device. */
export interface Connect {
	url: string;
	code: string;
	/** What the QR code holds. */
	qr: string;
	expires_ms: number;
	/** What Copy invite copies. */
	invite: string;
	/** The port address, only while their address needs fixing. */
	fallback_url?: string;
}

/**
 * A slow step's job: a person or a sandbox project being added,
 * updated, or removed.
 */
export interface Job {
	id: string;
	kind: JobKind;
	/**
	 * The person whose Vendetta it acts in; none for the admin's own,
	 * such as a person being added.
	 */
	person?: string;
	/** The person or project it makes or removes. */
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
	 * What it does in words, when its kind's are not enough: "Turn on
	 * Claude for Ana". Shown in place of the kind's.
	 */
	title?: string;
	/**
	 * How an added person connects a device, on their `people_add` once
	 * done and their Vendetta linked; `connect` makes a new code.
	 */
	connect?: Connect;
}

export type SandboxProjectState = "running" | "stopped" | "unreachable" | "unavailable" | "absent" | "updating" | "starting";

/** Someone a project is shared with, and the share's id. */
export interface SharedWith {
	person: string;
	display_name: string;
	share: string;
}

/** One of this person's projects. */
export interface MyProject {
	name: string;
	sandbox: boolean;
	/** A sandbox project's sandbox. */
	state?: SandboxProjectState;
	/**
	 * A host project's folder, which "Move into a sandbox" passes to
	 * `projects` `create {from: {existing}}`.
	 */
	folder?: string;
	shared_with: SharedWith[];
}

/** This device's person and their projects. */
export interface OverviewMe {
	name: string;
	display_name: string;
	admin: boolean;
	/** "3 projects · 1 shared with Ana". */
	line: string;
	/** Sandbox projects first; never the Master's. */
	projects: MyProject[];
}

export type SharingKind = "claude" | "codex" | "agy" | "git" | "voice" | "skill" | "mcp" | "tool" | "vault" | "item";

/** Where a shared item comes from, widest first. */
export type SharingSource = "everyone" | "person" | "project";

export type SharingState = "ok" | "own" | "unavailable" | "gone";

/** Where a Claude login comes from: this worker's own, or the coordinator's. */
export type LoginSource = "own" | "coordinator";

/** A Claude item's source: `sharing` `login` changes it on the list's own target. */
export interface SharingLogin {
	/** The source it uses now. */
	uses: LoginSource;
	/** The source named on this list's own target; none: the worker's default. */
	here?: LoginSource;
	/** The worker's default (`[claude] login`) now. */
	default: LoginSource;
	/** Whether to offer the choice: joined to a coordinator, or a source named. */
	choose: boolean;
}

/** One resolved entry of a Sharing list. */
export interface SharingItem {
	/** As the store keeps it: `claude`, `skill:humanizer`, `vault:pass://ID`. */
	what: string;
	kind: SharingKind;
	title: string;
	detail?: string;
	sources: SharingSource[];
	/**
	 * Set on the target this list belongs to: its switch turns it off.
	 * One that is not is dimmed ("From Everyone").
	 */
	here: boolean;
	state: SharingState;
	/** Running sandboxes that take it when next restarted. */
	restart?: string[];
	/**
	 * Your own agents' or project's Claude, which they always have: no
	 * switch, only its source.
	 */
	always?: boolean;
	/** Claude's: where its login comes from. */
	login?: SharingLogin;
}

/** The Everyone row: what every person and sandbox project gets. */
export interface EveryoneSharing {
	sharing: SharingItem[];
	line: string;
}

/**
 * This worker's own agents' list: skills and tools picked for them, and
 * their Claude's source while there is a choice.
 */
export interface HostSharing {
	sharing: SharingItem[];
}

export type PersonStatus = "online" | "offline" | "setting_up" | "removing";

/** The add job of a person being set up. */
export interface PersonSetup {
	job: string;
	step?: string;
	state: JobState;
	error?: string;
}

export type AddressState = "live" | "fix" | "offline";

/** A person's one address. */
export interface Address {
	state: AddressState;
	url: string;
}

/** One thing to do: open `url`, or copy `copy`. */
export interface FixStep {
	label: string;
	detail?: string;
	url?: string;
	copy?: string;
}

/** What makes a person's address live, as a list (never numbered). */
export interface AddressFix {
	title: string;
	steps: FixStep[];
	note?: string;
}

/** A project of a person's, or one of this person's shared with them. */
export interface PersonProject {
	name: string;
	/** Their name, or `me` for one of this person's shared with them. */
	owner: string;
	/** Theirs and shared with this person. */
	shared_with_me?: boolean;
	/** The share's id: received for theirs, given for this person's. */
	share?: string;
	state: SandboxProjectState;
}

/**
 * A person on People. On a person's own devices only `name`,
 * `display_name`, `status`, and `projects` are set; on the admin's, all.
 */
export interface OverviewPerson {
	name: string;
	display_name: string;
	status: PersonStatus;
	setup?: PersonSetup;
	/** Their Vendetta runs another build than the admin's: offer Update. */
	outdated?: boolean;
	/** "Their own Master". */
	master?: boolean;
	/** What to ask before turning their Master off. */
	master_off_confirm?: string;
	address?: Address;
	/** While `address.state` is `fix`: the steps, drawn as a list. */
	fix?: AddressFix;
	/**
	 * Their connected accounts in one line ("GitHub ana-k"); none when
	 * none is connected.
	 */
	account?: string;
	/** What People prints under the name. */
	line?: string;
	/** Theirs, then the admin's shared with them. Never their Master's. */
	projects: PersonProject[];
	/** Each of their projects' resolved list. */
	project_sharing?: Record<string, SharingItem[]>;
	/** Their resolved list: Everyone's and theirs. */
	sharing?: SharingItem[];
}

/** Which rows a Sharing list shows at all. */
export interface SharingAvailable {
	claude: boolean;
	git: boolean;
	voice: boolean;
	skills: boolean;
	passwords: boolean;
}

/** On a person's devices: what the admin gives them, never a switch. */
export interface AdminSharing {
	name: string;
	display_name: string;
	sharing: SharingItem[];
	project_sharing?: Record<string, SharingItem[]>;
}

/**
 * `people_overview` (People `overview` and the `people_overview` frame): one
 * read for People, a person, and each project screen. On the admin's
 * devices `everyone`, `projects`, `available`, and `jobs` are set; on a
 * person's, `admin` (what the admin gives them, read-only) instead.
 */
export interface PeopleOverview {
	me: OverviewMe;
	everyone?: EveryoneSharing;
	/** The agents this worker starts on its own host. */
	host?: HostSharing;
	people: OverviewPerson[];
	/** Each of the admin's sandbox projects' resolved list. */
	projects?: Record<string, SharingItem[]>;
	available?: SharingAvailable;
	jobs?: Job[];
	admin?: AdminSharing;
}

/**
 * A provider whose login an agent runs on: its harness's own, or the
 * coordinator's through its proxy (#370).
 */
export type LoginProvider = "claude" | "codex" | "google" | "native";

/**
 * A login: a provider and where it comes from. `agents create`'s
 * `login` (the one a new agent starts on), a running agent's `login` and
 * `logins` in `agents info`.
 */
export interface AgentLogin {
	provider: LoginProvider;
	source: LoginSource;
}

/**
 * A login a new agent of a harness can start on here, as the Login row
 * names it ("Claude · This worker").
 */
export interface LaunchLogin {
	provider: LoginProvider;
	source: LoginSource;
	label: string;
}

/** A login a placement rule denies, and why. */
export interface DeniedLogin {
	provider: LoginProvider;
	source: LoginSource;
	reason: string;
}

/** What placement rules deny one harness on one place (`options.placement`). */
export interface PlacementVerdict {
	/** Set: the harness may not start there, saying why. */
	reason?: string;
	/** The logins it may not start on there. */
	logins?: DeniedLogin[];
	/**
	 * What a start there takes when it differs from the harness's
	 * `default_login`.
	 */
	default_login?: AgentLogin;
}

/** One store entry: `to` gets `what`. */
export interface SharingEntry {
	to: string;
	what: string;
}

/** `sharing` `set`'s answer. */
export interface SharingSetResult {
	entry: SharingEntry;
	on: boolean;
}

/** `sharing` `login`'s answer. */
export interface SharingLoginResult {
	entry: SharingEntry;
	/** `own`, `coordinator`, or `default`. */
	login: string;
}

export type SourcesPlugin = "running" | "unavailable";

export type SourceState = "ok" | "refused" | "failed" | "own" | "locked";

export interface SourceItem {
	what: string;
	title: string;
	detail?: string;
	state: SourceState;
	reason?: string;
	/** Resolved for the target asked about. */
	on: boolean;
	sources?: SharingSource[];
}

/** `sharing` `sources`: what a picker lists. */
export interface SharingSources {
	plugin: SourcesPlugin;
	items: SourceItem[];
}

export interface SearchItem {
	what: string;
	title: string;
	detail?: string;
	on: boolean;
}

/** `sharing` `search`: single password items by title, never a value. */
export interface SharingSearch {
	items: SearchItem[];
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

/** One item of a `new_project` source, from its `ui_action` reply. */
export interface ProviderItem {
	id: string;
	title: string;
	subtitle?: string;
	private?: boolean;
	updated_ms?: number;
	clone_url: string;
}

/** How a sandbox project began. */
export type SandboxOrigin = "existing" | "new" | "clone" | "attached";

/** A sandbox project (`projects` `list`). */
export interface SandboxProject {
	name: string;
	state: SandboxProjectState;
	/** The person's checkout it was cloned from. */
	repo: string;
	origin: SandboxOrigin;
	/** It runs the image the person's Vendetta builds now. */
	image_current: boolean;
	/** Its memory limit; none when neither it nor `[sandboxes]` sets one. */
	memory?: string;
	/** Live agents in it. */
	agents: number;
	/** Its branches not yet fetched into `repo`. */
	unfetched?: string[];
	shares?: ShareTo[];
	error?: string;
	/** The host it runs on (`[hosts]`); none for this host. */
	host?: string;
}

/** A host a new sandbox project can run on (`projects` `list`'s `hosts`). */
export interface SandboxHost {
	name: string;
	tags?: string[];
}

/**
 * The `vendetta.toml` that declares an agent: always running, paused by a
 * stop, failed after a crash loop until the owner starts it; one whose file
 * lets it stop while idle is idle-stopped until something prompts it.
 */
export interface Declared {
	/** The project folder. */
	folder: string;
	/** Its id in the file. */
	id: string;
	paused: boolean;
	/** Stopped while idle: a prompt, schedule, or team update starts it. */
	idle_stopped: boolean;
	/** Why it failed: `crash_loop` or `start_uncertain`. */
	failed?: string;
}

export type ProjectFileState = "untrusted" | "invalid" | "missing" | "trusted";

export type DeclaredState = "running" | "starting" | "waiting" | "paused" | "idle_stopped" | "failed" | "superseded" | "awaiting_approval" | "untrusted";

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

/** A project's `vendetta.toml`, as `project_files` lists it. */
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

/** The worker of the coordinator an agent runs on, when it is another's. */
export interface TopicWorker {
	id: string;
	name: string;
}

/** What an agent is doing, from the router's leading status symbol. */
export type TopicState = "approval" | "question" | "running" | "limited" | "idle" | "starting" | "team_working" | "unknown" | "exited";

/** A chat's picture: exactly one of an emoji or an image. */
export interface Avatar {
	emoji?: string;
	/** A blob ID `fetch` returns: a square JPEG, PNG, or WebP. */
	image?: string;
	/**
	 * The image is one Vendetta drew for the conversation (a `gen-` ID,
	 * whose bytes never change), not one the owner set: the chat offers no
	 * Remove for it.
	 */
	generated?: boolean;
}

/** One tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`. */
export interface ToolCall {
	name: string;
	/** Its most telling input, shortened to one line. */
	detail?: string;
	/** Its result arrived: no call is open, and this was the turn's newest. */
	done?: boolean;
}

export type SubagentStatus = "pending" | "running" | "waiting";

/** A subagent working for a chat's agent, as its harness lists it. */
export interface Subagent {
	/** Its harness's id, stable while it runs. */
	id: string;
	/** Its task, as the call that started it described it. */
	description: string;
	status: SubagentStatus;
	/** Its agent type, such as `Explore`. */
	kind?: string;
	name?: string;
	model?: string;
	/** When it started, for its running time. */
	started_ms?: number;
	/** What its harness says it is doing, when that differs from its task. */
	activity?: string;
	/** Its calls in flight, oldest first, or with none open its newest, done. */
	tools?: ToolCall[];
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

/** Background work that keeps a chat's ended turn running. */
export interface TopicBackground {
	/** The jobs left running, servers not counted. */
	jobs: number;
	/** When the turn ended. */
	since_ms: number;
}

/**
 * The build of its harness a chat's agent runs, and the one a restart moves
 * it to, each where its file names a version.
 */
export interface StaleBuild {
	running?: string;
	installed?: string;
}

/** Whether a chat's history could be read (`Topic::history`). */
export type TopicHistory = "failed" | "retrying";

/**
 * The checkout a chat's agent works in: its project's chats are grouped
 * by it.
 */
export interface TopicCheckout {
	/** `host` or a project sandbox's name. */
	place: string;
	path: string;
	/** Its folder's name, as lists show it. */
	name: string;
	/**
	 * The branch it has out, a detached one's short commit; absent when
	 * unread.
	 */
	branch?: string;
	/**
	 * The agent's own folder in it, the home folder written `~`, as rows
	 * show it beside the branch.
	 */
	cwd?: string;
}

/** Where a new agent's start is. */
export type StartPhase = "launching" | "waiting" | "needs_you" | "failed";

/** A new agent's start, on its chat until the agent is ready. */
export interface Start {
	phase: StartPhase;
	/** The sentence to show: what waits on the owner, or why it failed. */
	reason?: string;
	/** When this phase began. */
	since_ms: number;
	/** `agents retry {topic}` runs the start again; only while failed. */
	retry?: boolean;
	/** A manager's start, which reports no `waiting` or `needs_you`. */
	manager?: boolean;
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
	/**
	 * The agent's subagents its harness lists as working, oldest started
	 * first, whatever the chat's state (background ones outlive a turn):
	 * live state, never history.
	 */
	subagents?: Subagent[];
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
	 * When its agent's status was last reported, while it reports no more
	 * (its harness's native bridge stopped): its state is stale since then; live
	 * state, never history.
	 */
	stale_ms?: number;
	/**
	 * While `limited`: when its provider's usage limit resets, where its
	 * harness knows; live state, never history.
	 */
	limit_resets_ms?: number;
	/**
	 * While `running` only for background work its ended turn left (sub-agents,
	 * shells, tasks; not servers): clients show it as background work since the
	 * turn ended, never as a running turn; live state, never history.
	 */
	background?: TopicBackground;
	/**
	 * While `running` a turn (not `background`): when the turn began, by the
	 * worker, so its elapsed time reads the same on every client and open;
	 * live state, never history.
	 */
	turn_started_ms?: number;
	/**
	 * When the owner's Stop reached its agent, while it has not exited: clients
	 * show it stopping, and Force stop (`agents force_stop`) once
	 * `FORCE_STOP_AFTER_MS` passed; live state, never history.
	 */
	stopping_ms?: number;
	/**
	 * Its agent runs an older build of its harness than a launch starts now:
	 * clients show "update available" with Restart (`agents restart`); live
	 * state, never history.
	 */
	stale_build?: StaleBuild;
	/**
	 * Its conversation's history could not be read from its transcript
	 * (`failed`), or is being read again at the owner's `retry_history`
	 * (`retrying`); absent once read. Clients show "Couldn't load this chat's
	 * history" with Retry while `failed`, never an empty chat; live state,
	 * never history.
	 */
	history?: TopicHistory;
	/**
	 * Its agent exited and its conversation can't continue (its saved
	 * conversation or project is gone): why, as a sentence. Clients show it
	 * with Delete in place of the composer; live state, never history.
	 */
	ended?: string;
	/**
	 * When auto-delete will remove this stopped conversation; absent while
	 * it is live, kept, otherwise exempt, or auto-delete is off.
	 */
	deletes_ms?: number;
	/** The project sandbox the agent runs in; absent for the host's own. */
	sandbox?: AgentSandbox;
	/**
	 * Another worker of the coordinator runs the agent; absent for the
	 * server's own (docs/app-protocol.md, "Workers").
	 */
	worker?: TopicWorker;
	/**
	 * The checkout or worktree its agent works in, by which a project's
	 * chats are grouped; absent in Chats and for another person's.
	 */
	checkout?: TopicCheckout;
	/** The project file that declares the agent; absent for any other. */
	declared?: Declared;
	/** Another person shares this chat; absent for one's own. */
	shared?: SharedFrom;
	/** Who this chat is shared with. */
	shares?: ShareTo[];
	/**
	 * A new agent's start, until it is ready: clients show it in place of
	 * the agent's state, and queue what the owner writes meanwhile.
	 */
	start?: Start;
	/**
	 * The hash of the chat's conversation, as `vendetta://conversation/HASH`
	 * and command mode's `looking_at` name it; absent while none is bound.
	 */
	conversation?: string;
	/**
	 * The chat's conversation as every endpoint of a coordinator's fleet
	 * names it alike, its worker's id with it: the coordinator's app and
	 * each worker's give the same chat their own `id`, so a client that
	 * switches endpoints finds its chats again by this. Absent while none is
	 * bound.
	 */
	fleet_key?: string;
}

/**
 * A page or app the owner put on their phone's or browser's Home Screen, as
 * its file now is. Every device of the owner sees the same list.
 */
export interface HomePin {
	/** The page's file name without `.html`, as [`Pin::page`]. */
	page: string;
	/** Its `<title>`, or its file name made readable. */
	title: string;
	/** The blob ID `fetch` returns its current content for. */
	blob: string;
	/**
	 * `SOURCE/ID` of the app the page is an instance of; absent for a page an
	 * agent wrote.
	 */
	app?: string;
	/**
	 * A plugin-UI icon name, as an app's manifest names it; absent when the
	 * page names none.
	 */
	icon?: string;
	/**
	 * A line the page keeps in its saved state as `glance`, such as today's
	 * sets; at most [`MAX_GLANCE_CHARS`] characters.
	 */
	glance?: string;
	/**
	 * The chat its sends go to: where it was last delivered or pinned;
	 * absent for the root chat.
	 */
	topic?: string;
}

/**
 * The `home` event: every Home Screen pin, in the order they were pinned,
 * replacing the last list.
 */
export interface Home {
	pins: HomePin[];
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
	/** This device's person is the admin: it manages people (People). */
	admin?: boolean;
	/**
	 * The server takes the `live` frame and shows Live Activities through
	 * APNs (`[plugins.app.apns]` set).
	 */
	live_activities?: boolean;
	/**
	 * A voice call can start: `[plugins.app.voice]` names a provider and a
	 * brain. Only the admin's devices get it.
	 */
	voice_conversation?: boolean;
	/**
	 * The worker still runs a binary an install has since replaced: clients
	 * show a banner asking the owner to restart it. The admin's devices only.
	 */
	worker_outdated?: boolean;
	/**
	 * The hello asked for `deflate: "stream"` and gets it: every frame after
	 * this one is binary, continuing one raw deflate stream (RFC 1951), each
	 * ending at a sync flush with its last four bytes (`00 00 ff ff`) left off.
	 */
	deflate_stream?: boolean;
}

/** `voice_start`: opens a voice call; one at a time per owner. */
export interface VoiceCallStart {
	request: string;
	/** The agent's chat; absent for the Master. */
	topic?: string;
	/** The transport kinds the client implements, most preferred first. */
	transports: string[];
}

/** The reply to `voice_start`. */
export interface VoiceCallStarted {
	request: string;
	ok: boolean;
	session?: string;
	/** `kind`, one of the client's `transports`, and that kind's fields. */
	transport?: Record<string, unknown>;
	/** When an unused transport stops working. */
	expires_ms?: number;
	message?: string;
}

/** Where a voice call is. */
export type VoiceCallPhase = "connecting" | "live" | "thinking" | "ended";

/** Why a voice call ended. */
export type VoiceCallEnd = "stopped" | "limit" | "connection" | "provider" | "brain" | "refused" | "replaced" | "hangup";

/** The `voice` event: a call's phase, focus, or focused agent changed. */
export interface VoiceCall {
	session: string;
	phase: VoiceCallPhase;
	/** The focused agent's chat; absent for the Master. */
	topic?: string;
	/** That agent's state, as in `topics`. */
	agent?: TopicState;
	/** Set when `phase` is `ended`. */
	reason?: VoiceCallEnd;
}

/** `voice_focus`: talk about another agent, or the Master when `topic` is absent. */
export interface VoiceCallFocus {
	session: string;
	topic?: string;
}

/**
 * `voice_provider`, both ways: an event between the voice provider and the
 * client's transport module, as its transport kind defines it; at most 4 KiB.
 */
export interface VoiceCallProvider {
	session: string;
	event: Record<string, unknown>;
}

/** `voice_stop`: ends the call. */
export interface VoiceCallStop {
	session: string;
}

/**
 * A harness's logo: blob IDs `fetch` returns, each named by its content, so
 * a client caches by ID. The SVG for browsers, a 96×96 PNG of it for the
 * rest; the dark variants for dark backgrounds, when the brand has them.
 */
export interface HarnessLogo {
	svg: string;
	png: string;
	svg_dark?: string;
	png_dark?: string;
}

/**
 * An agent harness as the apps show it. An id no
 * harness has shows as itself with the generic agent icon.
 */
export interface Harness {
	id: string;
	/** The one label every surface shows. */
	name: string;
	/** Absent when it has none: the generic agent icon. */
	logo?: HarnessLogo;
	/**
	 * What it can do (docs/protocol.md, "Harnesses"); clients ignore ones
	 * they do not know.
	 */
	capabilities: string[];
	/** The efforts a launch takes, lowest first; empty for none. */
	efforts: string[];
	/** New agents can run it. */
	launchable: boolean;
	/** Its harness is up. */
	running: boolean;
}

/** The `harnesses` event: the whole list, replacing the last. */
export interface Harnesses {
	harnesses: Harness[];
}

/** Whether the coordinator hears a worker, as its registry says. */
export type WorkerState = "linked" | "unreachable";

/** A worker of the coordinator, and where its app endpoint answers. */
export interface WorkerAddress {
	id: string;
	name: string;
	/** Its OS, as `std::env::consts::OS` names it (`linux`, `macos`). */
	os?: string;
	/**
	 * The owner's pick: a built-in icon's name or one emoji
	 * (`vendetta_protocol::worker_icon`); absent, the default for `os`.
	 */
	icon?: string;
	/**
	 * Its `wss://…/v1`, on the coordinator's app only; absent for a worker
	 * with no app endpoint, which apps never fall back to.
	 */
	url?: string;
	/** Whether the coordinator hears it now. */
	state: WorkerState;
}

/** The full state, sent when a device cannot resume from its cursor. */
export interface Snapshot {
	epoch: string;
	seq: number;
	device: string;
	features: Features;
	/** Every harness, in the server's order. */
	harnesses?: Harness[];
	groups: Group[];
	topics: Topic[];
	messages: Message[];
	root_read: string;
	queues: Queue[];
	/** The Progress of each chat that has one. */
	progress?: AgentProgress[];
	/**
	 * The chats whose older messages the server holds past the snapshot's
	 * [`SNAPSHOT_MESSAGES`], by topic, `""` for the root chat: an `older`
	 * request reads them.
	 */
	older?: string[];
	/**
	 * Every worker of this server's coordinator, which a client connects to
	 * directly, with the same token, while the coordinator does not answer.
	 * Empty from a worker with no coordinator.
	 */
	workers?: WorkerAddress[];
	/**
	 * The id of the worker this endpoint is, while it has a coordinator:
	 * a client paired with it never falls back from it, and reads another
	 * worker's chats read-only. Absent on the coordinator's app and on a
	 * worker with no coordinator.
	 */
	self_worker?: string;
	/** The owner's Home Screen pins, as the `home` event carries them. */
	home?: HomePin[];
}

/**
 * A client's request for a chat's messages before one it holds, as when
 * the owner scrolls up past them or a snapshot left a gap.
 */
export interface Older {
	request: string;
	/** Absent for the root chat. */
	topic?: string;
	/**
	 * A message ID: messages ordered before it are read, whether or not the
	 * server still holds it. Empty: the chat's newest.
	 */
	before: string;
	/** At most [`MAX_OLDER`]; 50 when absent. */
	limit?: number;
}

/**
 * The reply to `older`, to that connection alone and without `seq`: up to
 * `limit` messages before `before`, oldest first, and whether the server
 * holds older ones still.
 */
export interface OlderResult {
	request: string;
	/** Absent for the root chat. */
	topic?: string;
	before: string;
	messages: Message[];
	more: boolean;
}

/** A resumed connection; missed events follow. */
export interface Welcome {
	epoch: string;
	seq: number;
	device: string;
	features: Features;
	harnesses?: Harness[];
	/** As the snapshot's. */
	workers?: WorkerAddress[];
	/** As the snapshot's. */
	self_worker?: string;
}

/** A conversation from Vendetta's activity history. */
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
	/** Vendetta's identity for the conversation, which notification links hash. */
	conversation_key: string;
	/**
	 * The agent is muted, by the owner or its manager: History lists it
	 * below the rest, and searches rank it after them.
	 */
	muted: boolean;
	/** The owner keeps the conversation: auto-delete never removes it. */
	kept: boolean;
	/**
	 * It goes once idle for the server's `ephemeral_after_ms`; its
	 * `deletes_ms`, live or stopped, is when, while it stays idle.
	 */
	ephemeral: boolean;
	/** When auto-delete will remove this stopped conversation. */
	deletes_ms?: number;
	/** The project sandbox the agent runs in; absent for the host's own. */
	sandbox?: AgentSandbox;
	/** The project file that declares the agent. */
	declared?: Declared;
	/** Another person shares this conversation. */
	shared?: SharedFrom;
	/**
	 * Its picture, as its chat's `avatar` would be: the owner's for its
	 * chat, else the one drawn for the conversation (`generated`).
	 */
	avatar?: Avatar;
}

/** What a place is (docs/protocol.md, "Projects"). */
export type PlaceKind = "host" | "sandbox";

/** Why a project's agent cannot start on a place (docs/protocol.md, "Projects"). */
export type ProjectRefusal = "project_unknown" | "place_unknown" | "project_no_checkout" | "project_unreachable" | "worker_unreachable";

/**
 * A place a new agent could start on: `host`, this host, or a project
 * sandbox's name. It starts in its `checkout`, or with none, in a clone
 * when `clonable`; else it is refused, as `refused` and `reason` say.
 */
export interface ProjectPlace {
	place: string;
	/**
	 * A host (`host`: this one or another worker; also when absent) or
	 * a project's sandbox; pickers list hosts first.
	 */
	kind?: PlaceKind;
	/** A sandbox's host by its worker's name; none for this host. */
	on?: string;
	/** `linux` or `macos`; empty when the place did not say. */
	os: string;
	tags: string[];
	/** The project's checkout there. */
	checkout?: string;
	/** With no checkout, whether a start there clones one first. */
	clonable: boolean;
	refused?: ProjectRefusal;
	/** Why it cannot start there, for people. */
	reason?: string;
}

/** One checkout or worktree of a project's repository on one place. */
export interface ProjectCheckout {
	place: string;
	/** Its root, as the place sees it. */
	path: string;
	/** Its folder's name, as lists show it. */
	name: string;
	/** Its folder is gone; kept while history points at it. */
	gone: boolean;
}

/**
 * A project a new agent can start in: a record, one repository wherever
 * its checkouts are. `create` takes its `id` as `project_id`, one of its
 * `places` as `place`, and `project_set` its `name`, `color`, and
 * `default_place`.
 */
export interface ProjectChoice {
	id: string;
	/** Unique among the projects. */
	name: string;
	/** 0 to 11: hue `45 + 30 × color` degrees. */
	color: number;
	/** Where a launch with no `place` runs: `host` unless the owner set it. */
	default_place: string;
	/** The built-in Chats project: agents outside any repository. */
	chats: boolean;
	/** Its live agents. */
	agents: number;
	/** Every place it could start on, `default_place` first. */
	places: ProjectPlace[];
	/** Its checkouts and worktrees, by which a project's chats are grouped. */
	checkouts: ProjectCheckout[];
}

/**
 * `agents projects`' reply: every project, Chats among it, with the places
 * a new agent of each can start on.
 */
export interface ProjectChoices {
	projects: ProjectChoice[];
}

/** A model and effort; `None` leaves the provider's own default. */
export interface LaunchChoice {
	model?: string;
	effort?: string;
}

/**
 * A model a provider's picker offers: `id`, what a launch or a change takes,
 * and `name`, how the provider shows it ("Opus 5.5"; Codex its id).
 */
export interface LaunchModel {
	id: string;
	name: string;
	/**
	 * The login it runs on; the Login row's pick shows only its models.
	 * Absent: offered on every login.
	 */
	login?: LoginProvider;
	/** Set when only that source of its login has it. */
	source?: LoginSource;
}

/**
 * What a new agent of one provider can run with: suggested models (any
 * other may be typed), and what the agents a manager creates run with
 * unless it names its own. Its efforts, and whether a running agent of it
 * takes another model and effort (`changes_model_live`), are its [`Harness`]'s.
 */
export interface LaunchProvider {
	provider: string;
	models: LaunchModel[];
	team: LaunchChoice;
	/**
	 * Every login a new agent of it can start on here: coordinator ones
	 * only while joined and served; a sandbox's, what its Sharing grants.
	 */
	logins?: LaunchLogin[];
	/** The login a start naming none takes, placement aside. */
	default_login?: AgentLogin;
}

/**
 * `agents set_choice`: the model and effort a chat's running agent was
 * moved to, the part not changed absent. `queued` when it waits for the
 * running turn to end; `saved` when its restores run with them too.
 */
export interface AgentChoiceChange {
	model?: string;
	effort?: string;
	queued: boolean;
	saved: boolean;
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

/**
 * `agents create`'s reply, sent at once: the new agent's chat, which shows
 * its start (`Topic::start`) until the agent is ready.
 */
export interface CreatedAgent {
	topic: string;
}

/** `agents retry`'s reply: the chat whose start runs again. */
export interface RetriedStart {
	topic: string;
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
	/**
	 * Per project, the providers whose team model and effort there differ
	 * from their `team`, as that project's workflows set them.
	 */
	project_teams?: Record<string, Record<string, LaunchChoice>>;
	/**
	 * Per place (`host`, a sandbox, `WORKER`, `WORKER/SANDBOX`), per
	 * harness, what placement rules deny there: only places and harnesses
	 * with something denied.
	 */
	placement?: Record<string, Record<string, PlacementVerdict>>;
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

/** How far an agent is through its current turn's todo list. */
export interface TodoProgress {
	done: number;
	total: number;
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
	/** The project sandbox the agent runs in; absent for the host's own. */
	sandbox?: AgentSandbox;
	/** The project file that declares the agent. */
	declared?: Declared;
	/** Another person shares this conversation. */
	shared?: SharedFrom;
	/**
	 * A live agent's newest prompts, replies, and in-between text, oldest
	 * first, when it has a transcript.
	 */
	peek?: OverviewMessage[];
	/** A live agent's todo list of its current or last turn, in its chat. */
	todo?: TodoProgress;
	/** The schedule that started this live agent. */
	schedule?: string;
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

/** A project's own colour, as `canvas_color` set it or the server gave it. */
export interface ProjectColor {
	project: string;
	/** Another person's shared project: their name, which `canvas_color` takes. */
	person?: string;
	/** 0 to 11: hue `45 + 30 × color` degrees. */
	color: number;
}

/**
 * Every project colour the server keeps, each live project's among them,
 * so lists colour projects with no live agent: what `project_colors` answers.
 */
export interface ProjectColors {
	colors: ProjectColor[];
}

/**
 * Where a settings row's value comes from: a settings page's `toggle_row`
 * bound to a config key carries it as `source` (docs/dev/plugin-ui-settings.md,
 * "Where a value comes from"). `default`: neither layer sets it; `coordinator`:
 * the coordinator's shared layer ("From coordinator"); `here`: this worker's
 * config.toml ("Set here"). On the coordinator's own Settings, `coordinator`
 * is the shared layer every worker takes.
 */
export type SettingSource = "default" | "coordinator" | "here";

/**
 * Why the worker refused a request about a project sandbox, before
 * anything reached it: `send_failed` and `*_result` carry it as `reason`
 * beside a `message` for people.
 */
export type Refusal = "sandbox_stopped" | "sandbox_unreachable" | "sandbox_unavailable" | "sandbox_unsupported" | "sandbox_busy" | "sandbox_updating" | "share_none" | "sharer_only" | "share_revoked" | "peer_unreachable" | "peer_unsupported" | "not_sandbox" | "not_git" | "admin_only" | "starting" | "owner_only" | "sharing_not_here" | "sharing_chats" | "sharing_unknown" | "sharing_busy" | "host_busy" | "host_needs_coordinator" | "worker_unreachable" | "coordinator_unreachable";

