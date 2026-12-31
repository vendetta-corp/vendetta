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

/** What Always allow does on a permission dialog that offers it. */
export interface AlwaysAllow {
	/** What is allowed from then on, and where that is saved: shown with it. */
	says: string;
	/** What its press sends. */
	data: string;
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
	/** The call's other arguments, `name: value` a line each. */
	args?: string;
	/** Some of the call is not here: too long, or its harness can't say all of it. */
	partial?: boolean;
	/**
	 * `code` is the agent's plan, in Markdown: approved, it goes on with exactly that; its
	 * rejection may carry the owner's words.
	 */
	plan?: boolean;
	/** Why the provider asks. */
	reason?: string;
	/** The subagent whose call asks, by its task; absent for the agent's own. */
	agent?: string;
	/** Only the agent's terminal can answer it: the message has no buttons. */
	terminal?: boolean;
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
	/**
	 * An owner-only command an agent asked to run: the card says so, and allowing
	 * it is "Allowed", not "Confirmed".
	 */
	command?: boolean;
}

/** The agent that asks, or the computers that raised the card themselves. */
export interface SecretRequester {
	/** The agent's title. */
	name: string;
	provider?: string;
	project?: string;
	/** The container sandbox the agent runs in. */
	sandbox?: string;
	/** The worker the agent runs on, another than the one that shows this card. */
	worker?: string;
	/** The person whose agent it is, for a vault the admin shares. */
	person?: string;
	/**
	 * No agent asks: the computers whose own settings wait for the owner, one
	 * card for all with the same change; empty for one that has no name.
	 */
	computers?: string[];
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
	/** When it expires undecided; absent for one that waits until it is decided. */
	expires_ms?: number;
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

/** Whether a tool call's edit went through. */
export type EditStatus = "pending" | "applied" | "failed";

/** One file's part of an edit, as a bounded unified diff. */
export interface EditFile {
	path: string;
	/** Lines added and removed in all, also those `lines` leaves out. */
	added: number;
	removed: number;
	/** The file did not exist: `lines` shows only its start. */
	new_file?: boolean;
	/** `lines` stops short of the whole change. */
	truncated?: boolean;
	/**
	 * At most 40 lines, each starting with its kind: `+` added, `-` removed,
	 * a space for context, `@` for where a hunk begins (then its heading, possibly empty).
	 */
	lines: string[];
}

/** The code change one tool call makes, live while the agent works. */
export interface LiveEdit {
	/** Ties it to its tool line ([`EDIT_MARK`]): letters and digits. */
	key: string;
	status: EditStatus;
	/** The files it changes, up to 6; empty in an update that only moves `status`. */
	files?: EditFile[];
}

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

/**
 * What tapping a root-chat notice opens (`Notice::target`). `kind` is
 * `"resources"` (Resources), `"project"` (`name` the project), or `"topic"`
 * (`name` the chat); any other `kind` shows the text without a tap.
 */
export interface NoticeTarget {
	kind: string;
	name?: string;
}

/**
 * Extra metadata on a root-chat notice (`Message::notice`): the computer that
 * raised it and what a tap opens.
 */
export interface Notice {
	computer?: string;
	target?: NoticeTarget;
}

/** A spoken note on a marked send, or its spoken text. */
export interface Spoken {
	/** The mark it is the note of; absent for the message's own text. */
	mark?: number;
	/** The recording, while the server keeps it. */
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

/** A file of a group's message that this person can't open. */
export interface GroupFile {
	mime: string;
	size: number;
}

/** What a message of a group says beside its words. */
export interface InGroup {
	/** Its place in the group's chat, by which an ask names it. */
	n: number;
	/** Who wrote it. */
	by: number;
	/** Whom it names or answers. */
	to?: number[];
	/** It was longer: the rest is in its writer's own chat. */
	cut?: boolean;
	/** What the group calls who wrote it, for a person: they are told only who is in it now. */
	name?: string;
	/** It answers a message from before this person came. */
	re_earlier?: boolean;
	/** Its files that stay with the owner. */
	withheld?: GroupFile[];
	/** How many files an agent linked in it, which stay with the owner. */
	linked?: number;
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
	/**
	 * The log rows this becomes, by their `source`: the row takes its place, and nothing is matched
	 * by words. A running turn has one for each of `responses`, `""` where there is none; that is
	 * the row of its text, and each tool line's own row has the line's key ([`EDIT_MARK`]). Each
	 * message of a final reply names the reply's one row. An owner's message names its own from before
	 * the agent gets it where the harness's bridge tells the log, else once it was read. Empty on what never becomes a row, as a notice.
	 */
	sources?: string[];
	/**
	 * When each of `sources` was said, as the row will have it in `ts`: by the clock of the
	 * computer the chat runs on, unlike this message's own `ts`. 0 where that is not known.
	 */
	said?: number[];
	/**
	 * The chat in the log that `sources` and `call` are of, its `LogChat::id`: a chat can get
	 * another, and what was said before that is not in it. It comes with the first of them, in a
	 * whole `edit` where they come later than the message: a `progress` event never changes it.
	 */
	log_chat?: string;
	/**
	 * The code changes a running turn's tool calls make, live and in
	 * memory only: each `key` is the one the tool line of a `responses`
	 * entry carries ([`EDIT_MARK`]). Never sent to a device that turned live
	 * diffs off, never stored.
	 */
	edits?: LiveEdit[];
	/**
	 * The page with the turn's full uncommitted changes, `vendetta://page/diff/work-ID`,
	 * where the agent has a change to show.
	 */
	edits_link?: string;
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
	/**
	 * The tool call a question or a permission dialog is about, by its key, on their message (not
	 * in `approval`, which an older app would refuse whole) and on the `answered` one. The card
	 * stands after the row with that `source`, or last while there is none, and is always drawn
	 * while it is open. Once closed it goes with that row's `failed` or a `decision` row with this
	 * `call`. Absent where the harness names no call.
	 */
	call?: string;
	/** The approval's Always allow, beside its buttons. */
	always?: AlwaysAllow;
	/** The approval's Deny takes the owner's words as its press's `value`, as a plan's Reject does. */
	deny_words?: boolean;
	/** The agent waits for a typed reply to this message. */
	reply_prompt?: boolean;
	reply_to?: string;
	blobs?: BlobRef[];
	client_id?: string;
	outcome?: Outcome;
	/**
	 * Why the worker refused this owner message, on a `rejected` outcome; on
	 * a `waiting` receipt, what it waits for, where Vendetta knows it.
	 */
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
	/** Read back from the agent's transcript: never unread. */
	history?: boolean;
	/**
	 * A worker's note, such as an agent reloaded for new tools, or anything
	 * a muted agent's chat gets but an approval: a message that never
	 * pushes, counts as unread, or badges.
	 */
	quiet?: boolean;
	/**
	 * A manager's reply to a team update it did not flag, while its updates
	 * are quiet: `quiet` too. Clients fold each run of these, with the team
	 * updates that started them, into one row.
	 */
	routine?: boolean;
	/** Web links in the text, in order and without repeats. */
	links?: string[];
	/**
	 * Content keys: what a message says and which files it brings, by which its row in the message
	 * log is known.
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
	 * Extra metadata on a root-chat notice: the computer that raised it and
	 * what a tap opens.
	 */
	notice?: Notice;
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
	/** Of a message in a group chat, which only the message log has. */
	in_group?: InGroup;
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
	/** The `sources` of `responses`, one each; empty where none has one. */
	sources?: string[];
	/** The `said` of `responses`, one each, as `sources`. */
	said?: number[];
	/** Every response that is thinking, by index, ascending. */
	thinking?: number[];
	/** The message's web links and references after the change, in full. */
	links?: string[];
	refs?: Ref[];
	/**
	 * The live edits that are new or changed, each replacing the held one
	 * with its `key`; an update with no `files` changes only its status.
	 */
	edits?: LiveEdit[];
	edits_link?: string;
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
 * What became of an owner's message, by its ID alone, as the server may no
 * longer hold the message: the `receipt` event, and each entry of a
 * snapshot's `waiting`.
 */
export interface MessageReceipt {
	/** Absent for the root chat. */
	topic?: string;
	id: string;
	/** Absent when nobody knows any more. */
	receipt?: Receipt;
	/** As the message's own. */
	cancellable?: boolean;
	/** What a waiting one waits for, as the message's own. */
	reason?: string;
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

/** Whether another person's worker answers. */
export type PeerState = "linked" | "unreachable";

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
	/**
	 * A project another person shares: whether their worker answers, from
	 * its chats or, with none yet, from the share.
	 */
	shared_state?: PeerState;
	/** The project's sandbox, when it is a sandbox project. */
	sandbox?: AgentSandbox;
	/**
	 * The project record this group is (`agents projects`' `id`), by which
	 * groups are keyed; absent for another person's shared project, whose
	 * ids are theirs.
	 */
	project_id?: string;
}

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

/**
 * A provider whose login an agent runs on: its harness's own, or the
 * coordinator's through its proxy (#370).
 */
export type LoginProvider = "claude" | "codex" | "google" | "native";

/** Where a Claude login comes from: this worker's own, or the coordinator's. */
export type LoginSource = "own" | "coordinator";

/**
 * A login: a provider and where it comes from. `agents create`'s
 * `login` (the one a new agent starts on), a running agent's `login` and
 * `logins` in `agents info`.
 */
export interface AgentLogin {
	provider: LoginProvider;
	source: LoginSource;
}

/** A login a new agent of a harness can start on here. */
export interface LaunchLogin {
	provider: LoginProvider;
	source: LoginSource;
	/**
	 * What the Login row calls a harness's own login ("omp's own login");
	 * it words the others by the place's computer ("Claude on desk").
	 */
	label: string;
	/**
	 * The coordinator has none, so it falls to this computer's own, which
	 * has none either: the row says "signed out" beside it.
	 */
	signed_out?: boolean;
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

/**
 * The `vendetta.toml` that declares an agent: always running, paused by a
 * stop, failed after a crash loop until the owner starts it; one whose file
 * lets it stop while idle is idle-stopped until something prompts it.
 */
export interface Declared {
	/** The project folder. */
	folder: string;
	/** The worker that runs the file: `start_declared` takes it as `at`. */
	worker?: string;
	/** Its id in the file. */
	id: string;
	paused: boolean;
	/** Stopped while idle: a prompt, schedule, or team update starts it. */
	idle_stopped: boolean;
	/** Why it failed: `crash_loop`, `start_uncertain` or `conversation_gone`. */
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

/** An agent, schedule, or workflow a trusted project file added, waiting for approval. */
export interface PendingItem {
	/** `agent`, `schedule`, or `workflow`. */
	kind: string;
	id: string;
	/** What approving it starts: the agent, or the schedule. */
	agent?: DeclaredAgent;
	schedule?: FileSchedule;
}

/** A project's `vendetta.toml`, as `project_files` lists it. */
export interface ProjectFile {
	folder: string;
	/**
	 * The worker that runs it, whose folder that is: `trust_project`,
	 * `approve_project_item`, and `start_declared` take it back as `at`.
	 */
	worker?: string;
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
	/** The owner's installed workflows it applies to its agents, by name. */
	workflows?: string[];
	/**
	 * Agents, schedules, and workflows added to the trusted file since it was
	 * trusted: none runs until the owner approves it (`approve_project_item`).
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

/** The member an idle manager's team waits for or works through, and what it needs. */
export interface TopicMember {
	/** Its chat, which clients open on a tap; absent where none is listed. */
	topic?: string;
	state: TopicState;
	/** Who and what in words, as clients show it: "Spawn check codex needs a sign-in". */
	text: string;
}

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

/** How far the deletion of a chat is that waits for its computer. */
export type DeletionState = "waits" | "sent" | "refused";

/** The owner's deletion of a chat whose computer was off. */
export interface TopicDeletion {
	state: DeletionState;
	/** Its computer's name. */
	computer?: string;
	/** Why its computer kept it, once `refused`: a sentence without its full stop. */
	reason?: string;
}

/** A chat's place in the log. */
export interface ChatInLog {
	/** Its computer, as `computers` names it; empty for one with no coordinator. */
	worker: string;
	/** `LogChat::id`. */
	chat: string;
}

/**
 * Why a chat may lack messages (`Topic::lacks`): one from before the server started, which the
 * message log has nothing of.
 */
export type TopicLacks = "loading" | "unsaved" | "away" | "missing" | "unreadable" | "unconnected";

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

/**
 * A kind of run: a machine a plugin starts at a service for the agents on
 * it, gone with the last of them. Its words and mark are the plugin's.
 */
export interface RunKind {
	/** What its places are named after: `KIND`, and `KIND-NAME` for one run. */
	kind: string;
	/** "Acme run": a new one is a "New Acme run". */
	name: string;
	/** Its mark in a terminal: one Nerd Font glyph. */
	glyph: string;
	/** Its mark elsewhere, in one colour, drawn in the text's: an SVG. */
	svg: string;
	/** The same as a 96×96 PNG, base64. */
	png: string;
}

/** A new agent's start, on its chat until the agent is ready. */
export interface Start {
	phase: StartPhase;
	/** The sentence to show: what waits on the owner, or why it failed. */
	reason?: string;
	/** When this phase began. */
	since_ms: number;
	/**
	 * While `launching`, what its place is made with first: the step it is
	 * on, one of `steps` (docs/protocol.md, "Jobs").
	 */
	step?: string;
	steps?: string[];
	/**
	 * Where the agent will run, as its chat will name it: a worker, a
	 * sandbox (`WORKER/SANDBOX`, `SANDBOX` off a coordinator), or a run once
	 * it has a name; none for this computer's own. It stays once failed.
	 */
	place?: string;
	/** The kind of the run made for it. */
	run?: RunKind;
	/** `agents retry {topic}` runs the start again; only while failed. */
	retry?: boolean;
	/** A manager's start, which reports no `waiting` or `needs_you`. */
	manager?: boolean;
}

/** Why a chat settled. */
export type SettledWhy = "manual" | "pr_merged" | "pr_closed" | "read" | "idle";

/** A settled chat: when it settled and why. */
export interface Settled {
	at_ms: number;
	why: SettledWhy;
}

/** Where a pull request stands. */
export type PullState = "open" | "merged" | "closed";

/** A chat's pull request. */
export interface TopicPull {
	number: number;
	state: PullState;
}

/**
 * What a row shows of its agent's work in git: the lines its open change
 * adds and removes (else its newest change's), and its pull request.
 */
export interface TopicGit {
	added: number;
	removed: number;
	pr?: TopicPull;
}

/** A group's member, also one that left. */
export interface GroupMember {
	/** Never another's in this group. */
	no: number;
	/** What the group calls it. */
	name: string;
	/** Its own chat; absent while there is none. */
	topic?: string;
	/** Absent for a person. */
	harness?: string;
	left?: boolean;
	/** Something asked of it waits or runs. */
	busy?: boolean;
	/**
	 * What holds that up: `working` (on something else), `question` and `approval` (its own chat
	 * has the card), `limit`, `exited`, `cleared` or `no_input`. A person is told only `turn` (it
	 * has not begun) and `owner` (it asks its owner something).
	 */
	waits_for?: string;
	/** When the usage limit it waits for ends, where known. */
	resets_ms?: number;
}

/** A person of the host in a group. */
export interface GroupPerson {
	/** Never another's or a member's in this group. */
	no: number;
	/** What the group calls them. */
	name: string;
	/** Their name in the list of people here; for the owner alone, absent for one of another computer. */
	person?: string;
	left?: boolean;
}

/** One member asked by one message. */
export interface GroupAsk {
	/** The place of the message in the group's chat (`InGroup::n`). */
	row: number;
	/** Who asks. */
	from: number;
	member: number;
	/**
	 * `waiting`, `held` (the owner lets it answer), `given`, `answered`, `own_chat` (it answered in
	 * its own chat alone), `unanswered`, `cancelled` or `may_have_arrived`.
	 */
	state: string;
	/**
	 * Why it ended without an answer: `owner` or `author` (who took it back), `stopped`, `outdated`,
	 * `left`, `lost`, `interrupted`, `error`, `exited`, `cleared`, `not_started`, `moved` or
	 * `deleted`; for a person `failed` stands for the most of them.
	 */
	why?: string;
	/** It can be asked again. */
	again?: boolean;
}

/** A group as it is now. */
export interface TopicGroup {
	/**
	 * The number of who reads it here: 0 for the owner, else a person of the host, who changes
	 * nobody in it and is told of no other's asks.
	 */
	you?: number;
	/** For the owner also those that left, by which their messages are named. */
	members?: GroupMember[];
	/** The people beside the owner, for the owner also those that left. */
	people?: GroupPerson[];
	/** Who was asked in its newest messages, and in any older one all that waits, runs or is held. */
	asks?: GroupAsk[];
	/** The sandbox its agents work in; absent for one of agents outside every sandbox. */
	sandbox?: string;
	/**
	 * For the owner, whom the project its agents work in is shared with, by display name: they read
	 * those agents' own chats, with what the group asks them.
	 */
	read_by?: string[];
	/**
	 * Who keeps the group can't be reached: a message waits on the device, and nothing else can
	 * be done with it.
	 */
	away?: boolean;
	/** Why it is away for longer, as a sentence: it can't go to the coordinator. */
	rests?: string;
	/** Why nothing can be done with it but deleting it, as a sentence. */
	out_of_use?: string;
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
	/**
	 * On a manager's chat: its replies to team updates alert the owner as
	 * any reply does (its own Manager updates setting, else the global one);
	 * absent on any other chat.
	 */
	team_updates?: boolean;
	/** The chats of the managers whose teams this agent is in, oldest first. */
	managers?: string[];
	/**
	 * On an idle or team-working manager's chat: the member its team waits for or works
	 * through, at any depth; live state, never history.
	 */
	team_member?: TopicMember;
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
	 * The commands, watchers, servers and other tasks its agent runs in the
	 * background now, in a turn or after it; not its `subagents`. `agent_jobs`
	 * tells of them; live state, never history.
	 */
	running_jobs?: number;
	/**
	 * While `running` a turn (not `background`): when the turn began, by the
	 * worker, so its elapsed time reads the same on every client and open;
	 * live state, never history.
	 */
	turn_started_ms?: number;
	/**
	 * Its harness's permission mode (`default`, `plan`, …) as it reports it,
	 * for the composer; absent where the harness reports none.
	 */
	permission_mode?: string;
	/**
	 * Its agent runs without a terminal: no pane to attach to or view.
	 * Live state, never history.
	 */
	headless?: boolean;
	/**
	 * When the model or effort its agent's next prompt runs with last changed, or
	 * its context was compacted: a client that shows them reads `info` again when
	 * this moves; live state, never history.
	 */
	choice_ms?: number;
	/**
	 * While its agent compacts its conversation, as its harness says: when that
	 * began. Clients say "Compacting…" where they show it at work, whatever its
	 * `state`; its messages stay as they are. Live state, never history.
	 */
	compacting_ms?: number;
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
	 * The owner deleted it while its computer was off, and it stays until that computer is back:
	 * clients say so (`TopicDeletion::says`) and take it back (`agents take_back_deletion`);
	 * live state, never history.
	 */
	deletion?: TopicDeletion;
	/**
	 * The chat is kept in the message log: an app draws it from there, and of what comes live only
	 * what is not a row yet. Absent, it is drawn from its messages, which are those since the
	 * server started: the log has nothing of it yet, or no more.
	 */
	log?: ChatInLog;
	/** The same of a chat someone shares, in their log: of its rows an app keeps nothing on the device. */
	shared_log?: ChatInLog;
	/**
	 * Why its messages from before the server started are not there, while the message log has
	 * nothing of it. Clients say so, never show an empty chat; live state, never history. A reason
	 * a reader does not know is none.
	 */
	lacks?: TopicLacks;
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
	 * names it; a session's copies in other places share it, so only links
	 * go by it. Absent while none is bound.
	 */
	conversation?: string;
	/**
	 * The chat's conversation in its own place, which no copy of its session
	 * elsewhere shares; every endpoint of a coordinator's fleet names it alike,
	 * though each gives the chat its own `id`. A client finds a chat an alert names, or
	 * one listed late, by this, and what acts on one chat names it by
	 * this. It changes when the worker joins or leaves a coordinator. Absent
	 * while none is bound.
	 */
	fleet_key?: string;
	/** The harness provider ID (`claude`, `codex`, `omp`, `opencode`, …); absent while unbound. */
	provider?: string;
	/**
	 * While the owner has snoozed the chat: when it comes back, unless a
	 * question, an approval, an error or a new reply wakes it first. The
	 * owner's, the same on every device; absent once it wakes.
	 */
	snoozed_until_ms?: number;
	/**
	 * While the chat is settled (done with, never stopped or deleted): when
	 * and why. The owner's, the same on every device; absent once any new
	 * event brings it back.
	 */
	settled?: Settled;
	/**
	 * What its agent's changes add up to and its pull request, where the
	 * worker knows them (the `diff` plugin's changes); live state, never history.
	 */
	git?: TopicGit;
	/**
	 * The chat is a group's: who is in it, and how what was asked of them stands. No agent has
	 * this chat; it is drawn from its `log` alone.
	 */
	group_chat?: TopicGroup;
}

/**
 * What a client asks for when the owner expands a tool line: the call whose
 * [`EDIT_MARK`] key it carries, read from the agent's transcript at that
 * moment. Answered by `tool_detail_result`; the worker keeps nothing of it.
 */
export interface ToolDetailRequest {
	request: string;
	/** The chat the line is in; absent for the root chat. */
	topic?: string;
	/** The line's key: letters and digits, at most 32. */
	key: string;
}

/** How a [`ToolField`]'s value reads. */
export type FieldStyle = "prose" | "code";

/** One argument of a tool call, or one part of an object or array argument. */
export interface ToolField {
	/** The argument's name, or an array item's number from 1; empty for an input that is one string. */
	label: string;
	/**
	 * Its value, with real line breaks and quotes. Empty for an object or array, whose
	 * parts follow it one level deeper.
	 */
	text: string;
	style: FieldStyle;
	/** It fits beside its label. */
	short?: boolean;
	/** How many objects and arrays it is inside. */
	depth?: number;
}

/** Where a tool call stands. */
export type ToolStatus = "running" | "ok" | "failed";

/** One tool call in full, bounded. */
export interface ToolDetail {
	key: string;
	/** The tool's own name, as its line shows it. */
	name: string;
	status: ToolStatus;
	/**
	 * What it was given, as fields, short ones before long ones at each depth. At most
	 * [`DETAIL_INPUT_FIELDS`] and [`DETAIL_INPUT_BYTES`], from the first field on.
	 */
	input: ToolField[];
	/** `input` stops short of the whole. */
	input_truncated?: boolean;
	/**
	 * What it returned, as text: the last [`DETAIL_OUTPUT_LINES`] lines and
	 * [`DETAIL_OUTPUT_BYTES`] bytes. Absent while it runs, and when its
	 * harness does not record results.
	 */
	output?: string;
	/** `output` starts after the output's start. */
	output_truncated?: boolean;
}

/**
 * The reply to `tool_detail`, to that connection alone and without `seq`.
 * `detail` is absent when the call can no longer be read: its transcript is
 * gone, its harness has none, or it is older than the worker reads.
 */
export interface ToolDetailResult {
	request: string;
	topic?: string;
	key: string;
	detail?: ToolDetail;
}

/** What a background job is. */
export type AgentJobKind = "command" | "server" | "watcher" | "subagent" | "task";

/** One job an agent runs in the background now. */
export interface AgentJob {
	/** Its harness's id, stable while it runs. */
	id: string;
	kind: AgentJobKind;
	/** What it is, on one line: its description, else its command. */
	title?: string;
	started_ms?: number;
}

/**
 * One background job in full, bounded. Its text is the job's own, with no
 * terminal escapes: plain text, never markdown.
 */
export interface JobDetail {
	id: string;
	/** Its command: the first [`JOB_TEXT_BYTES`]. Absent when it has none. */
	command?: string;
	/** `command` stops short of the whole. */
	command_truncated?: boolean;
	/**
	 * What it printed so far: the last [`JOB_OUTPUT_LINES`] lines and
	 * [`JOB_TEXT_BYTES`], empty before it prints. Absent when it can't be read.
	 */
	output?: string;
	/** `output` starts after the output's start. */
	output_truncated?: boolean;
	/** It was seen to end: its harness's records say so, or its process is gone. */
	ended?: boolean;
}

/** The background jobs an agent has now, servers among them. */
export interface AgentJobs {
	jobs: AgentJob[];
	/**
	 * Its harness, or its computer's worker, doesn't say what they are:
	 * `jobs` has at most their kinds.
	 */
	untold?: boolean;
	/**
	 * The job asked for, also when it is not one of `jobs`: it ended if it says
	 * so, else whether it still runs can't be told.
	 */
	open?: JobDetail;
}

/**
 * What a client asks for while it shows an agent's background jobs: all of
 * them, and `job` in full. Read at that moment; the worker keeps nothing of it.
 */
export interface AgentJobsRequest {
	request: string;
	/** The agent's chat; absent for the root chat. */
	topic?: string;
	/** The `id` of one of the jobs, at most 128 bytes. */
	job?: string;
}

/** The reply to `agent_jobs`, to that connection alone and without `seq`. */
export interface AgentJobsResult {
	request: string;
	topic?: string;
	jobs: AgentJobs;
}

/** What a [`Part`] is. */
export type PartKind = "text" | "tool" | "edit" | "run" | "thinking";

/** What a run's work was, as its line counts it. */
export type WorkKind = "read" | "edit" | "run" | "web" | "agent" | "other" | "think";

/** How much of one kind of work a run holds. */
export interface WorkCount {
	kind: WorkKind;
	count: number;
}

/** Tool calls and thoughts between two pieces of agent text, folded into one line. */
export interface ToolRun {
	/** How the line starts: `Worked 9m`, `Working` while its calls go on, `Thought` without any. */
	label: string;
	/** The whole line read aloud: `Worked 9m, 6 reads, 3 edits, 5 commands, 14 lines added, 2 removed`. */
	spoken: string;
	/** What it did, in the order a line shows it: only the kinds it has. */
	work: WorkCount[];
	/** How long it took, in seconds, when the chat's times tell. */
	seconds?: number;
	/** Lines the run's live edits added and removed; zero without any. */
	added: number;
	removed: number;
	/** The run is the running turn's newest and its calls go on. */
	working?: boolean;
	/** The `Tool` and `Thinking` parts it folds, in order; its edit cards follow it as parts of their own. */
	parts: Part[];
}

/**
 * One piece of a shown response, in the order the agent made them. The kit
 * builds them (`Message::parts`); a client draws them one after another.
 */
export interface Part {
	kind: PartKind;
	/** `Text`: the markdown. `Tool`: its line, `⏺ Bash(cargo test)`. Empty for `Edit`. */
	text: string;
	/** `Tool` and `Edit`: the call's key; a `Tool` with none cannot be expanded. */
	key?: string;
	/** `Edit`: the change. */
	edit?: LiveEdit;
	/** `Run`: the calls it folds. */
	run?: ToolRun;
}

export interface QueueItem {
	id: string;
	text: string;
	/** It was on its way when its computer stopped, and may have arrived: `again` sends it again. */
	unconfirmed?: boolean;
}

/** An agent chat's messages waiting for the end of the agent's turn. */
export interface Queue {
	topic: string;
	items: QueueItem[];
	/** The item being handed to the agent now; not one of `items`. */
	sending?: string;
	/** A Stop, a refused message or one that may have arrived stopped it until the owner resumes it. */
	paused: boolean;
}

/** What the server offers this device. */
export interface Features {
	personal_hub: boolean;
	/** Replies can be read aloud. */
	narration: boolean;
	/** When the computer running narration is off: e.g. `"Voice runs on NAME, which is off"`. */
	narration_away?: string;
	/** Replies are rewritten for listening, so clients send them whole. */
	narration_rewrite: boolean;
	/** Voice can be transcribed, which spoken marks need. */
	transcription?: boolean;
	/** When the computer running transcription is off. */
	transcription_away?: string;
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
	/** This device's person is the admin. */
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
	/** The server judges a `send` that comes again by its `ago_ms`. */
	send_age?: boolean;
	/** The server takes the `live_text` frame. */
	live_text?: boolean;
	/** `agents` `restart` takes `headless` (`true` without a terminal, `false` in one). */
	restart_headless?: boolean;
	/** `agents` `restart` takes `login`. */
	restart_login?: boolean;
	/** Group chats can be made here: absent, an app shows nothing of them. */
	groups?: boolean;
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

/**
 * What a list says of a chat with a `log`, which an app may never have opened: in the snapshot's
 * `lines` and the `chat_line` event, whole each time. What is live is not in it, as an app has
 * that of every chat: it says a running turn's newest words and an open card in place of `preview`.
 */
export interface ChatLine {
	topic: string;
	/**
	 * The newest message outside a folded routine run, or at all in a chat of those alone, in one
	 * line; absent while there is none.
	 */
	preview?: string;
	/** When that was said, else when the chat was made. */
	active_ms: number;
	/**
	 * Messages past what was read that count, in a muted chat only what sounds despite that. All
	 * of them, live ones too: an app adds none.
	 */
	unread: number;
	/** Rows are read up to this place of `log_chat`; `Topic::read` still marks what is no row. */
	read_n: number;
	/**
	 * The place of the chat's newest row in `log_chat`, 0 while it has none: what "Mark as read"
	 * from a list sends as `n`, also for a chat never opened on the device.
	 */
	newest_n: number;
	/** The chat in the log all this is of, its `LogChat::id`. */
	log_chat: string;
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
	/** Set for a run's worker: its kind, whose name and mark its chats carry. */
	run?: RunKind;
	/**
	 * Its `wss://…/v1`, on the coordinator's app only; absent for a worker
	 * with no app endpoint, which no app can choose.
	 */
	url?: string;
	/** Whether the coordinator hears it now. */
	state: WorkerState;
	/**
	 * `unreachable` because its Vendetta is older than the coordinator's:
	 * linked, and to be updated first.
	 */
	needs_update?: boolean;
	/**
	 * No chat starts there nor moves there: the coordinator's own computer, unless its
	 * config lets agents run there.
	 */
	no_agents?: boolean;
}

/**
 * The groups a project's agents, and each team's members, are listed in,
 * top to bottom (docs/protocol.md, List order); a chat is in the first that matches.
 */
export type ListBand = "pinned" | "declared" | "live" | "exited";

/** One row of a section: a chat, and where it sits. */
export interface ListRow {
	/** The chat's topic ID. A chat with several managers has a row beneath each. */
	topic: string;
	/**
	 * How many managers above it the row is listed beneath, 0 to 8; its
	 * manager is the nearest row above it one level up.
	 */
	depth: number;
	/** The group it sorts in among its siblings; a reorder moves it only within it. */
	band: ListBand;
	/**
	 * On a top-level row of a member none of whose managers share its
	 * project: its oldest manager's chat, which the row reads "Managed by".
	 */
	managed_by?: string;
	/**
	 * On a nested row whose chat's project differs from its manager's: the
	 * row shows the chat's project.
	 */
	elsewhere?: boolean;
}

/** One project's chats in the list. */
export interface ListSection {
	/** The group's ID; `ungrouped` for chats in none. */
	id: string;
	/** The group's name; `Other` for chats in none. */
	title: string;
	/** Its rows in display order, each manager followed by its team at any depth. */
	rows: ListRow[];
}

/**
 * The `list` event: every chat in the order every client shows it
 * (docs/app-protocol.md, Chat list), whole, replacing the last. The server
 * computes it; clients never sort it.
 */
export interface ChatList {
	/** The Master's chat, above every section; absent when there is none. */
	master?: string;
	/** The projects in order: Chats, pinned projects in pin order, then the rest. */
	sections?: ListSection[];
}

/** The `pinned` event: the owner's pins, both lists whole, replacing the last. */
export interface Pinned {
	/** Pinned agents' chats, as topic IDs, in the order pinned. */
	agents?: string[];
	/** Pinned projects by title (`NAME · SHARER` for a shared one), in pin order. */
	projects?: string[];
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
	/** What the list says of each chat with a `log`. */
	lines?: ChatLine[];
	/**
	 * The chats whose older messages the server holds past the snapshot's
	 * [`SNAPSHOT_MESSAGES`], by topic, `""` for the root chat: an `older`
	 * request reads them.
	 */
	older?: string[];
	/**
	 * Every owner message that waits for its agent, also one past the
	 * snapshot's messages or from before a restart. One a client holds as
	 * waiting that is not here waits no longer. Always sent: without it a
	 * client knows only of the messages the snapshot carries.
	 */
	waiting?: MessageReceipt[];
	/**
	 * Every worker of this server's coordinator, which the owner can choose
	 * in a client to connect to instead, with the same token.
	 * Empty from a worker with no coordinator.
	 */
	workers?: WorkerAddress[];
	/**
	 * The id of the worker this endpoint is, while it has a coordinator:
	 * a client paired with it reads another worker's chats read-only while
	 * the coordinator does not hear that worker. Absent on the coordinator's app and on a
	 * worker with no coordinator.
	 */
	self_worker?: string;
	/**
	 * This server's own address, `https://HOST/`, which its links name: a client
	 * may reach it at another.
	 */
	web_base?: string;
	/**
	 * The web app's address at that worker's coordinator, where the other
	 * workers' chats are; absent where the coordinator names none.
	 */
	coordinator_web?: string;
	/** The chat list in the order every client shows it (`list` event). */
	list?: ChatList;
	/** The owner's pins (`pinned` event). */
	pinned?: Pinned;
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
	/** As the snapshot's. */
	web_base?: string;
	/** As the snapshot's. */
	coordinator_web?: string;
	/** The chat list now, as the snapshot's; the missed events follow it. */
	list?: ChatList;
}

/** What a conversation link opens: what `agents` `conversation` answers. */
export interface LinkedChat {
	/** The app chat of the conversation the link names. */
	topic?: string;
	/**
	 * The conversation in the message log, also where no app chat has it. The reply a link names
	 * is the row whose message has its `anchor`.
	 */
	log?: ChatInLog;
	/** Without either, why, in words to show. */
	reason?: string;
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
	/** Vendetta's identity for the conversation as this endpoint sees it. */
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
export type PlaceKind = "host" | "sandbox" | "run";

/** Why a project's agent cannot start on a place (docs/protocol.md, "Projects"). */
export type ProjectRefusal = "project_unknown" | "place_unknown" | "project_no_checkout" | "project_unreachable" | "worker_unreachable";

/**
 * A place a new agent could start on: `host`, this host, or a project
 * sandbox's name. It starts in its `checkout`, or with none, in a clone
 * when `clonable`; else it is refused, as `refused` and `reason` say.
 * A `run` place makes a new run named after the project, and with `-NAME`
 * added to it, the run of that name.
 */
export interface ProjectPlace {
	place: string;
	/**
	 * A host (`host`: this one or another worker; also when absent) or
	 * a project's sandbox; pickers list hosts first.
	 */
	kind?: PlaceKind;
	/**
	 * A sandbox's host, or the worker that makes a run, by its worker's
	 * name; none for this host.
	 */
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
	/**
	 * The owner set `default_place`: a picker starts on it, not on `auto`.
	 * `project_set` with the place `auto` ends that.
	 */
	pinned?: boolean;
	/**
	 * The place `auto`, where a launch may name it: pickers list it first,
	 * and start on it unless `pinned`.
	 */
	auto?: ProjectPlace;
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
	/** The kinds of run its places offer, by which clients word and draw them. */
	runs?: RunKind[];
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
	/**
	 * The efforts it takes, lowest first, where they are not all its
	 * harness's; empty for none.
	 */
	efforts?: string[];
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
 * What an agent runs with when nobody picks a model or an effort. What its
 * harness doesn't say is absent.
 */
export interface StartDefault {
	/** The project folder whose own settings make it differ; absent: anywhere else. */
	folder?: string;
	/** The login it starts on; absent: its harness's `default_login`. */
	login?: AgentLogin;
	/** The model, by its id in the harness's list when that has it. */
	model?: string;
	/** That model's name. */
	name?: string;
	/** The effort of a model `efforts` doesn't have. */
	effort?: string;
	/** The effort each model starts at, by its id. */
	efforts?: Record<string, string>;
}

/**
 * `agents set_choice`: the model and effort a chat's running agent was
 * moved to, the part not changed absent. `queued` when it waits for the
 * running turn to end; `saved` when its restores run with them too;
 * `switching` when the agent has not finished, and may yet refuse or ask.
 */
export interface AgentChoiceChange {
	model?: string;
	effort?: string;
	queued: boolean;
	saved: boolean;
	switching?: boolean;
}

/**
 * `agents team_choices` and `set_team_choice`: what the agents a manager
 * creates run with, by provider, unless its create names its own; a part
 * left out is that provider's `team` in `options`.
 */
export interface TeamChoices {
	choices: Record<string, LaunchChoice>;
}

/**
 * `agents team_updates` and `set_team_updates`: whether a manager's replies to
 * team updates alert the owner as any reply does; the global setting for
 * `team_updates`, and the one `set_team_updates` set (a chat's effective one).
 */
export interface TeamUpdates {
	on: boolean;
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
	/**
	 * Per place (`host`, or another worker `WORKER`), per harness that can run
	 * headless there, whether headless is that computer's default (`true`) or
	 * regular is (`false`). Absent for a place or harness: headless is not
	 * offered there.
	 */
	headless?: Record<string, Record<string, boolean>>;
	/**
	 * Per place, as `headless`, per harness, what an agent there runs with
	 * when nobody picks: for each login and project folder that makes it
	 * differ. Absent for a place or harness: not known (yet); an entry
	 * without a model: its harness doesn't say.
	 */
	defaults?: Record<string, Record<string, StartDefault[]>>;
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
	/** Muted chats are hidden in Overview unless "Show muted" is active. */
	muted?: boolean;
	/** When this agent last replied or finished a turn, when known. */
	last_reply_ms?: number;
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

/** An earlier epoch of a log, and its last change. */
export interface LogEpoch {
	epoch: string;
	until: number;
}

/** A place in one computer's log. An app gives it back as it got it. */
export interface LogPlace {
	epoch: string;
	rev: number;
	seen: number;
	before?: LogEpoch[];
}

/** A computer whose chats can be read here: `computers`' answer lists them. */
export interface LogComputer {
	/** Its worker's ID, empty for one with no coordinator; `person:NAME` for who shares chats. */
	worker: string;
	name?: string;
	/** Where its log stands; absent while there is nothing of it yet. */
	at?: LogPlace;
	/** It can't be reached: its chats are as they were then. */
	as_of?: number;
	/** Its log can't be read now; the others can. */
	failed?: boolean;
	/**
	 * How many logs it lost are read here with it: with another number than before its chats are
	 * listed again.
	 */
	earlier?: number;
}

/** `computers`' answer. */
export interface LogComputers {
	computers: LogComputer[];
	/** Who shares chats could not be asked for: those not here may still. */
	partly?: boolean;
}

/** A kept chat, whatever its age. */
export interface LogChat {
	id: string;
	harness: string;
	/**
	 * Its conversation's name, the one its live chat has as `fleet_key`: the same after a log is
	 * lost and made anew, when `id` is another. Absent for a chat with no conversation.
	 */
	fleet_key?: string;
	project?: string;
	title?: string;
	created: number;
	/** Its newest row's place, and when that was said. */
	n: number;
	ts: number;
	/** Read up to this place. */
	read_n: number;
}

/** `chats`' answer: the last active first. */
export interface LogChats {
	chats: LogChat[];
	/** There are more: ask again with `after`, the last one's `ts` and `id`. */
	more?: boolean;
}

/**
 * How a permission dialog ended. What the call was given is on the call's own row alone, which
 * `about` names. A subagent's call has no row in the chat: then `about` is absent, and the row's
 * `name` is the tool. A dialog nobody is known to have answered has no row.
 */
export interface LogDecision {
	/** The call's key: its row's `source`, and the card's `call`. Absent where it is not known. */
	call?: string;
	allowed: boolean;
	/**
	 * `owner`, here or in the agent's terminal, or `rule`, one the owner or the harness set, with
	 * nobody asked. Of any other, say only what was decided.
	 */
	by: string;
}

/** A stored picture or file, read with `file`. */
export interface LogFile {
	hash: string;
	size: number;
	mime: string;
}

/** One row of a chat, whole, as it is now. */
export interface LogRow {
	chat: string;
	/** Its name in the chat, which never changes. */
	key: number;
	/** Its place, from 1 on without holes; absent while a message waits. */
	n?: number;
	rev: number;
	/**
	 * What the harness's record of it is called, the same however often it is read: a tool call's
	 * key, as its line in a running turn has it and `tool_detail` takes it; of anything else, an
	 * ID only compared with a live message's `sources`. A message given to the agent has its own
	 * from the start, also while it waits. Absent on what neither says.
	 */
	source?: string;
	/**
	 * `message`, `reply`, `thinking`, `tool`, `question`, `approval` (a plan), `answer`, `file`,
	 * `decision`, `notice` or `place`.
	 */
	kind: string;
	/** Of a message: `waiting`, `given`, `read`, `cancelled`, `refused` or `may_have_arrived`. */
	state?: string;
	why?: string;
	/** The key of the row it replies to or answers, or whose call it decides. */
	about?: number;
	/**
	 * What a message was sent under: the `client_id` of one an app sent and that was saved before its
	 * agent got it, else an ID of the log's own.
	 */
	request?: string;
	ts: number;
	/** What it said was deleted. */
	erased?: boolean;
	/** What to draw, its ID `CHAT.KEY`; absent for a row that draws no message. */
	message?: Message;
	/** The tool's name, or what a notice says. */
	name?: string;
	/**
	 * A tool call's whole line, `⏺ Bash(cargo test)`, as a running turn shows it but without its
	 * key, which is the row's `source`. Absent where only the tool's name is known. Of a group's
	 * notice: what it says, as a sentence.
	 */
	line?: string;
	/** How a tool call ended; absent while it runs. */
	failed?: boolean;
	/** Of a `decision`: how a permission dialog ended; `ts` says when. */
	decision?: LogDecision;
	files?: LogFile[];
}

/** `page`'s answer. */
export interface LogPage {
	/** Oldest first; on the newest page those still waiting for a place come last. */
	rows: LogRow[];
	/** There are older rows. */
	more?: boolean;
	at: LogPlace;
}

/** `changes`' answer. */
export interface LogChanges {
	/** The log asked has not come as far as the app has: keep what is there. */
	behind?: boolean;
	/** The place is not one of this log: read its chats anew. */
	anew?: boolean;
	rows?: LogRow[];
	/** Every chat described anew or with new rows. */
	chats?: LogChat[];
	/** The deleted chats' IDs. */
	gone?: string[];
	/** Ask after this next; at once with `more`. */
	at?: LogPlace;
	more?: boolean;
	/** As a computer's `earlier`, with `at`. */
	earlier?: number;
}

/** `file`'s answer. */
export interface LogFilePart {
	/** Base64, 512 KB at most; empty past its end, absent when it is not here (yet). */
	data?: string;
}

export interface GroupInvite {
	/** As `group_add_person` names them. */
	person: string;
	name: string;
}

/** `group_people`'s answer: whom the owner can add to a group. */
export interface GroupPeople {
	people?: GroupInvite[];
}

/**
 * Why the worker refused a request about a project sandbox, before
 * anything reached it: `send_failed` and `*_result` carry it as `reason`
 * beside a `message` for people.
 */
export type Refusal = "sandbox_stopped" | "sandbox_unreachable" | "sandbox_unavailable" | "sandbox_unsupported" | "sandbox_busy" | "sandbox_updating" | "share_none" | "sharer_only" | "share_revoked" | "peer_unreachable" | "peer_unsupported" | "not_sandbox" | "not_git" | "admin_only" | "starting" | "owner_only" | "sharing_not_here" | "sharing_chats" | "sharing_unknown" | "sharing_busy" | "host_busy" | "host_needs_coordinator" | "worker_unreachable" | "coordinator_unreachable" | "chat_runs" | "copy_lacks" | "copy_unclear" | "project_unknown" | "project_no_checkout" | "chat_moved" | "declared" | "page_not_shown" | "unsupported";

