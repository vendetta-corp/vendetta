// Generated from crates/app-wire/src/lib.rs by its wire_types_are_current test; do not edit.
import Foundation

/// A button that confirms something irreversible, or backs out; or a
/// question's Other / custom or note, which also makes the composer reply to
/// its card: the reply is that answer.
public enum WireButtonRole: String, Codable, Equatable, Sendable {
	case destructive
	case cancel
	case reply
}

public struct WireButton: Codable, Equatable, Sendable {
	public let text: String
	public let data: String
	public let role: WireButtonRole?

	public init(text: String, data: String, role: WireButtonRole?) {
		self.text = text
		self.data = data
		self.role = role
	}
}

/// What a track's text is, which says what a change to it means.
public enum WireSubtitleRole: String, Codable, Equatable, Sendable {
	/// The voice-over's words: a changed line is voiced again.
	case narration
	/// Text drawn on the frames.
	case onscreen
	/// Captions.
	case subtitles
}

/// A video's timed text track, kept as normalized WebVTT.
public struct WireSubtitle: Codable, Equatable, Sendable {
	/// The kept copy, `m-` and 32 hex digits.
	public let id: String
	/// The file as the agent named it.
	public let file_name: String
	public let role: WireSubtitleRole
	/// What clients call it: the link's text, the name's words, or the role.
	public let label: String
	/// A language tag from the file's name, such as `en` or `pt-BR`.
	public let language: String?
	/// Its cues; 0 once the copy is gone.
	public let cues: UInt32

	public init(id: String, file_name: String, role: WireSubtitleRole, label: String, language: String?, cues: UInt32) {
		self.id = id
		self.file_name = file_name
		self.role = role
		self.label = label
		self.language = language
		self.cues = cues
	}
}

/// An attachment; `fetch` returns its bytes.
public struct WireBlobRef: Codable, Equatable, Sendable {
	public let id: String
	public let mime: String
	public let size: UInt32
	public let width: UInt32?
	public let height: UInt32?
	public let file_name: String?
	/// Seconds of a voice note or spoken reply.
	public let duration: UInt32?
	/// Milliseconds of a video or audio file.
	public let duration_ms: UInt32?
	/// A video's frames a second: its first video track's samples over
	/// their length, a variable rate's average, to three decimals.
	public let frame_rate: Double?
	/// A video's timed text tracks, in link order: each streams through
	/// `media` as WebVTT.
	public let subtitles: [WireSubtitle]?

	public init(id: String, mime: String, size: UInt32, width: UInt32?, height: UInt32?, file_name: String?, duration: UInt32?, duration_ms: UInt32?, frame_rate: Double?, subtitles: [WireSubtitle]?) {
		self.id = id
		self.mime = mime
		self.size = size
		self.width = width
		self.height = height
		self.file_name = file_name
		self.duration = duration
		self.duration_ms = duration_ms
		self.frame_rate = frame_rate
		self.subtitles = subtitles
	}
}

public struct WireMarkRect: Codable, Equatable, Sendable {
	public let x: Double
	public let y: Double
	public let w: Double
	public let h: Double

	public init(x: Double, y: Double, w: Double, h: Double) {
		self.x = x
		self.y = y
		self.w = w
		self.h = h
	}
}

/// A freehand highlight: `width` is a fraction of the image's width.
public struct WireMarkStroke: Codable, Equatable, Sendable {
	public let width: Double
	public let points: [[Double]]

	public init(width: Double, points: [[Double]]) {
		self.width = width
		self.points = points
	}
}

/// What a cue mark suggests doing to its cue.
public enum WireCueEdit: String, Codable, Equatable, Sendable {
	/// Its text becomes `suggest`.
	case change
	/// It goes.
	case remove
	/// A new cue with `suggest` follows cue `cue`, from `at_ms`.
	case add
}

/// The owner's note on a place in a photo, video, or audio file: a region of a
/// photo, a frame (`at_ms`) or segment (`start_ms`..`end_ms`) of a video,
/// optionally with a region on it, or a time or segment of an audio file, with
/// no region; or a cue of a video's track (`track`, `cue`), with a suggested
/// change to it (`cue_edit`, `suggest`) or a note alone. Coordinates are 0..1 of the image as displayed, from
/// its top left.
public struct WireMark: Codable, Equatable, Sendable {
	/// Its shown order, 1 to N across the message.
	public let number: UInt32
	/// The blob it marks: on a stored message, the server's `m-` copy.
	public let blob: String
	public let note: String?
	public let at_ms: UInt32?
	public let start_ms: UInt32?
	public let end_ms: UInt32?
	public let rect: WireMarkRect?
	public let stroke: WireMarkStroke?
	/// The subtitle track of `blob` a cue mark is on.
	public let track: String?
	/// Its cue's number in the track, from 1; for an added cue, the cue it
	/// follows (0 before the first).
	public let cue: UInt32?
	public let cue_edit: WireCueEdit?
	/// The owner's wording for a changed or added cue.
	public let suggest: String?

	public init(number: UInt32, blob: String, note: String?, at_ms: UInt32?, start_ms: UInt32?, end_ms: UInt32?, rect: WireMarkRect?, stroke: WireMarkStroke?, track: String?, cue: UInt32?, cue_edit: WireCueEdit?, suggest: String?) {
		self.number = number
		self.blob = blob
		self.note = note
		self.at_ms = at_ms
		self.start_ms = start_ms
		self.end_ms = end_ms
		self.rect = rect
		self.stroke = stroke
		self.track = track
		self.cue = cue
		self.cue_edit = cue_edit
		self.suggest = suggest
	}
}

/// The owner's note on a plugin page's node (docs/app-protocol.md, "Page
/// marks"): a line or range of its `lines`, from 0, or the node itself.
public struct WirePageMark: Codable, Equatable, Sendable {
	public let number: UInt32
	public let plugin: String
	public let page: String
	public let node: String
	public let line: UInt32?
	public let end_line: UInt32?
	public let note: String

	public init(number: UInt32, plugin: String, page: String, node: String, line: UInt32?, end_line: UInt32?, note: String) {
		self.number = number
		self.plugin = plugin
		self.page = page
		self.node = node
		self.line = line
		self.end_line = end_line
		self.note = note
	}
}

/// A page mark as a message shows it: what it is on, in the plugin's words.
public struct WirePageMarkShown: Codable, Equatable, Sendable {
	public let number: UInt32
	public let plugin: String
	public let page: String
	public let item: String
	/// The lines' labels, such as `new 42 to new 44`; absent for the node.
	public let `where`: String?
	public let note: String

	public init(number: UInt32, plugin: String, page: String, item: String, where: String?, note: String) {
		self.number = number
		self.plugin = plugin
		self.page = page
		self.item = item
		self.where = `where`
		self.note = note
	}
}

public struct WireQuestionOption: Codable, Equatable, Sendable {
	public let number: UInt32
	public let label: String
	public let detail: String?
	public let recommended: Bool
	public let selected: Bool
	/// The button data that picks this option.
	public let data: String

	public init(number: UInt32, label: String, detail: String?, recommended: Bool, selected: Bool, data: String) {
		self.number = number
		self.label = label
		self.detail = detail
		self.recommended = recommended
		self.selected = selected
		self.data = data
	}
}

public enum WireAnswerBy: String, Codable, Equatable, Sendable {
	/// In the agent's live session: its buttons, or a reply to the card.
	case now
	/// Only by sending a message: the agent exited, and a message resumes
	/// its conversation.
	case message
	/// Not at all any more.
	case noLonger = "no_longer"
}

public enum WireUnanswerableReason: String, Codable, Equatable, Sendable {
	/// The agent exited.
	case exited
	/// Another process took the conversation over.
	case restarted
	/// Vendetta restarted and lost it; one still open is asked again.
	case vendettaRestarted = "vendetta_restarted"
	/// It closed or changed in the agent's terminal.
	case closed
	/// It was answered already.
	case answered
	/// Vendetta cannot reach the agent's live session.
	case unreachable
}

/// How an approval or question can be answered from here, and why not.
public struct WireAnswerable: Codable, Equatable, Sendable {
	public let by: WireAnswerBy
	public let reason: WireUnanswerableReason?

	public init(by: WireAnswerBy, reason: WireUnanswerableReason?) {
		self.by = by
		self.reason = reason
	}
}

/// One page of a native question menu.
public struct WireQuestion: Codable, Equatable, Sendable {
	/// The page's place among several questions; absent on the review page.
	public let step: UInt32?
	public let steps: UInt32?
	/// The review page lists every answer before submitting.
	public let review: Bool
	public let prompt: String
	public let multi: Bool
	/// No options: the answer is typed.
	public let freeform: Bool
	public let options: [WireQuestionOption]
	/// Custom, note, done, back, submit, and cancel, in that order.
	public let actions: [WireButton]
	/// The custom answer and note given so far.
	public let extras: [String]
	/// Picking an option answers at once.
	public let submits_on_pick: Bool
	/// The menu takes no more answers: answered, cancelled, or resolved in the
	/// agent's terminal. Its buttons are gone.
	public let resolved: Bool?
	/// How it can be answered from here.
	public let answerable: WireAnswerable?

	public init(step: UInt32?, steps: UInt32?, review: Bool, prompt: String, multi: Bool, freeform: Bool, options: [WireQuestionOption], actions: [WireButton], extras: [String], submits_on_pick: Bool, resolved: Bool?, answerable: WireAnswerable?) {
		self.step = step
		self.steps = steps
		self.review = review
		self.prompt = prompt
		self.multi = multi
		self.freeform = freeform
		self.options = options
		self.actions = actions
		self.extras = extras
		self.submits_on_pick = submits_on_pick
		self.resolved = resolved
		self.answerable = answerable
	}
}

/// One question of an answer, as asked, with what was picked or typed.
public struct WireAnsweredItem: Codable, Equatable, Sendable {
	public let header: String?
	public let question: String
	/// The options picked, in their order.
	public let choices: [String]?
	public let custom: String?
	public let note: String?

	public init(header: String?, question: String, choices: [String]?, custom: String?, note: String?) {
		self.header = header
		self.question = question
		self.choices = choices
		self.custom = custom
		self.note = note
	}
}

/// What the owner answered to an agent's question, once the agent took it.
public struct WireAnswered: Codable, Equatable, Sendable {
	/// Cancelled instead of answered.
	public let cancelled: Bool
	public let items: [WireAnsweredItem]

	public init(cancelled: Bool, items: [WireAnsweredItem]) {
		self.cancelled = cancelled
		self.items = items
	}
}

/// What Always allow does on a permission dialog that offers it.
public struct WireAlwaysAllow: Codable, Equatable, Sendable {
	/// What is allowed from then on, and where that is saved: shown with it.
	public let says: String
	/// What its press sends.
	public let data: String

	public init(says: String, data: String) {
		self.says = says
		self.data = data
	}
}

/// How the owner's answer to a permission dialog ended.
public enum WireApprovalDecision: String, Codable, Equatable, Sendable {
	/// Allowed once: the agent makes the call again, which then runs.
	case allowed
	case denied
	/// Closed without an answer from here: in the terminal, or it went away.
	case closed
}

/// A provider's permission dialog, on the message holding its Allow and
/// Deny buttons: the call it asks about, and how it ended.
public struct WireApproval: Codable, Equatable, Sendable {
	/// The tool, as the provider names it: `Bash`, `Edit`.
	public let tool: String
	/// What the call is for, in the agent's words.
	public let title: String?
	/// The command, URL, pattern, or other argument it acts on.
	public let code: String?
	/// The file an edit, write, or read touches.
	public let path: String?
	/// The text an edit replaces.
	public let old: String?
	/// An edit's replacement, or what a write puts in the file.
	public let new: String?
	/// The call's other arguments, `name: value` a line each.
	public let args: String?
	/// Some of the call is not here: too long, or its harness can't say all of it.
	public let partial: Bool?
	/// `code` is the agent's plan, in Markdown: approved, it goes on with exactly that; its
	/// rejection may carry the owner's words.
	public let plan: Bool?
	/// Why the provider asks.
	public let reason: String?
	/// The subagent whose call asks, by its task; absent for the agent's own.
	public let agent: String?
	/// Only the agent's terminal can answer it: the message has no buttons.
	public let terminal: Bool?
	/// Absent while the dialog is open.
	public let decision: WireApprovalDecision?
	/// How it can be answered from here.
	public let answerable: WireAnswerable?

	public init(tool: String, title: String?, code: String?, path: String?, old: String?, new: String?, args: String?, partial: Bool?, plan: Bool?, reason: String?, agent: String?, terminal: Bool?, decision: WireApprovalDecision?, answerable: WireAnswerable?) {
		self.tool = tool
		self.title = title
		self.code = code
		self.path = path
		self.old = old
		self.new = new
		self.args = args
		self.partial = partial
		self.plan = plan
		self.reason = reason
		self.agent = agent
		self.terminal = terminal
		self.decision = decision
		self.answerable = answerable
	}
}

/// What an ask wants the owner to type.
public struct WireSecretAsk: Codable, Equatable, Sendable {
	/// The agent's words, such as "GitHub 2FA code": shown as its own.
	public let label: String
	/// The page a browser tool types it into, `https://HOST`.
	public let origin: String?

	public init(label: String, origin: String?) {
		self.label = label
		self.origin = origin
	}
}

/// One change a config confirmation applies, in the server's words.
public struct WireSecretChange: Codable, Equatable, Sendable {
	public let title: String
	public let detail: String

	public init(title: String, detail: String) {
		self.title = title
		self.detail = detail
	}
}

/// What a confirmation applies: config's secrets, or what agents may do in
/// the owner's place.
public struct WireSecretConfirm: Codable, Equatable, Sendable {
	/// What the card names after "asks you to confirm", in the server's words.
	public let title: String
	public let changes: [WireSecretChange]
	/// An owner-only command an agent asked to run: the card says so, and allowing
	/// it is "Allowed", not "Confirmed".
	public let command: Bool?

	public init(title: String, changes: [WireSecretChange], command: Bool?) {
		self.title = title
		self.changes = changes
		self.command = command
	}
}

/// The agent that asks, or the computers that raised the card themselves.
public struct WireSecretRequester: Codable, Equatable, Sendable {
	/// The agent's title.
	public let name: String
	public let provider: String?
	public let project: String?
	/// The container sandbox the agent runs in.
	public let sandbox: String?
	/// The worker the agent runs on, another than the one that shows this card.
	public let worker: String?
	/// The person whose agent it is, for a vault the admin shares.
	public let person: String?
	/// No agent asks: the computers whose own settings wait for the owner, one
	/// card for all with the same change; empty for one that has no name.
	public let computers: [String]?

	public init(name: String, provider: String?, project: String?, sandbox: String?, worker: String?, person: String?, computers: [String]?) {
		self.name = name
		self.provider = provider
		self.project = project
		self.sandbox = sandbox
		self.worker = worker
		self.person = person
		self.computers = computers
	}
}

/// An item a read asks for, as its password manager describes it.
public struct WireSecretItem: Codable, Equatable, Sendable {
	/// `SCHEME://VAULT/ITEM/FIELD`.
	public let reference: String
	/// The password manager as the owner knows it: "Proton Pass".
	public let provider: String
	public let vault: String
	public let title: String
	/// `login`, `note`, `card`, `ssh_key`, `custom`, or the provider's own.
	public let kind: String
	public let field: String

	public init(reference: String, provider: String, vault: String, title: String, kind: String, field: String) {
		self.reference = reference
		self.provider = provider
		self.vault = vault
		self.title = title
		self.kind = kind
		self.field = field
	}
}

/// A vault a save may go to.
public struct WireSecretVault: Codable, Equatable, Sendable {
	public let id: String
	public let name: String

	public init(id: String, name: String) {
		self.id = id
		self.name = name
	}
}

/// What a save writes, and where.
public struct WireSecretSave: Codable, Equatable, Sendable {
	public let provider: String
	/// The new item's title.
	public let title: String
	/// The fields it writes, by name, such as `password`.
	public let fields: [String]
	/// The vault the agent named, by ID: the picker's first choice.
	public let vault: String
	/// The vaults the owner may pick, the agent's first.
	public let vaults: [WireSecretVault]

	public init(provider: String, title: String, fields: [String], vault: String, vaults: [WireSecretVault]) {
		self.provider = provider
		self.title = title
		self.fields = fields
		self.vault = vault
		self.vaults = vaults
	}
}

/// How long the owner's yes lasts.
public enum WireSecretScope: String, Codable, Equatable, Sendable {
	/// The requesting conversation, across resumes, until deleted (7 days at most).
	case session
	/// The one call.
	case once
	/// Every agent of its project, for the time its choice's label names.
	case project
	/// Every agent of its project, until the owner removes it from the allow list.
	case always
}

/// One way to allow, as a button.
public struct WireSecretChoice: Codable, Equatable, Sendable {
	public let scope: WireSecretScope
	/// As the server words it: "This session", "Once", "Project, 8 h", "Always".
	public let label: String
	public let data: String

	public init(scope: WireSecretScope, label: String, data: String) {
		self.scope = scope
		self.label = label
		self.data = data
	}
}

public enum WireSecretState: String, Codable, Equatable, Sendable {
	case allowed
	case denied
	/// Undecided for 10 minutes.
	case expired
	/// Decided elsewhere, in a way this card cannot tell, or ended undecided
	/// (the worker restarted).
	case closed
}

/// How a secret request ended.
public struct WireSecretDecision: Codable, Equatable, Sendable {
	public let state: WireSecretState
	/// An allowed request's scope, when known.
	public let scope: WireSecretScope?
	/// The vault an allowed save went to, by name.
	public let vault: String?

	public init(state: WireSecretState, scope: WireSecretScope?, vault: String?) {
		self.state = state
		self.scope = scope
		self.vault = vault
	}
}

/// What a secret request asks for: to read items, to save a new one, a
/// value the owner types, or to confirm config's secrets or what agents may
/// do in the owner's place.
public enum WireSecretAccess: String, Codable, Equatable, Sendable {
	case read
	case save
	case ask
	case confirm
}

/// An agent's request for a password manager's secret, on the message
/// holding its buttons. Never a value.
public struct WireSecretCard: Codable, Equatable, Sendable {
	/// The worker's request ID.
	public let request: String
	public let access: WireSecretAccess
	public let requester: WireSecretRequester
	/// What a read asks for.
	public let items: [WireSecretItem]?
	/// What a save writes.
	public let save: WireSecretSave?
	/// What an ask wants typed: its choice's press carries `value`.
	public let ask: WireSecretAsk?
	/// What a confirmation applies.
	public let confirm: WireSecretConfirm?
	/// The agent's words, untrusted: shown as plain text, marked as its own.
	public let reason: String?
	/// The command it will run, cut to 200 characters; the agent's words too.
	/// Only while open: the settling edit drops it.
	public let command: String?
	/// When it expires undecided; absent for one that waits until it is decided.
	public let expires_ms: Int64?
	/// The ways to allow, the first the default.
	public let choices: [WireSecretChoice]
	/// Deny's button.
	public let deny: String
	/// Absent while open.
	public let decision: WireSecretDecision?

	public init(request: String, access: WireSecretAccess, requester: WireSecretRequester, items: [WireSecretItem]?, save: WireSecretSave?, ask: WireSecretAsk?, confirm: WireSecretConfirm?, reason: String?, command: String?, expires_ms: Int64?, choices: [WireSecretChoice], deny: String, decision: WireSecretDecision?) {
		self.request = request
		self.access = access
		self.requester = requester
		self.items = items
		self.save = save
		self.ask = ask
		self.confirm = confirm
		self.reason = reason
		self.command = command
		self.expires_ms = expires_ms
		self.choices = choices
		self.deny = deny
		self.decision = decision
	}
}

public enum WirePlanStatus: String, Codable, Equatable, Sendable {
	case pending
	case active
	case done
	case blocked
	case abandoned
}

/// A link to another agent's chat, or to one final reply in it.
public struct WireRef: Codable, Equatable, Sendable {
	/// The link as the text has it.
	public let link: String
	/// The app chat of that conversation, when there is one.
	public let topic: String?
	/// The reply's anchor, for a link to one reply.
	public let anchor: String?

	public init(link: String, topic: String?, anchor: String?) {
		self.link = link
		self.topic = topic
		self.anchor = anchor
	}
}

public struct WireProgressItem: Codable, Equatable, Sendable {
	/// Stable within its plan while the item continues.
	public let id: String
	public let text: String
	public let status: WirePlanStatus
	/// Who does it: the reference as `refs` lists one.
	public let link: WireRef?
	/// The change holding its work: `vendetta://page/diff/change-ID`.
	public let change: String?

	public init(id: String, text: String, status: WirePlanStatus, link: WireRef?, change: String?) {
		self.id = id
		self.text = text
		self.status = status
		self.link = link
		self.change = change
	}
}

public struct WireProgressSummary: Codable, Equatable, Sendable {
	public let done: UInt32
	/// Every item but abandoned ones.
	public let total: UInt32
	public let active: UInt32
	public let pending: UInt32
	public let blocked: UInt32
	public let abandoned: UInt32
	/// The first item in progress.
	public let now: WireProgressItem?
	/// The first pending item after `now`, else the first pending one.
	public let next: WireProgressItem?
	/// The last done item, in list order.
	public let last_done: WireProgressItem?

	public init(done: UInt32, total: UInt32, active: UInt32, pending: UInt32, blocked: UInt32, abandoned: UInt32, now: WireProgressItem?, next: WireProgressItem?, last_done: WireProgressItem?) {
		self.done = done
		self.total = total
		self.active = active
		self.pending = pending
		self.blocked = blocked
		self.abandoned = abandoned
		self.now = now
		self.next = next
		self.last_done = last_done
	}
}

public struct WireProgressPhase: Codable, Equatable, Sendable {
	public let name: String
	public let items: [WireProgressItem]

	public init(name: String, items: [WireProgressItem]) {
		self.name = name
		self.items = items
	}
}

/// An agent's plan as the strip and the card show it: its Progress.
public struct WireProgress: Codable, Equatable, Sendable {
	/// New when a plan is created or replaced.
	public let id: String
	/// Grows with each change of this plan.
	public let rev: UInt64
	public let summary: WireProgressSummary
	public let phases: [WireProgressPhase]

	public init(id: String, rev: UInt64, summary: WireProgressSummary, phases: [WireProgressPhase]) {
		self.id = id
		self.rev = rev
		self.summary = summary
		self.phases = phases
	}
}

public enum WireProgressChangeKind: String, Codable, Equatable, Sendable {
	case added
	case removed
	case pending
	case started
	case done
	case blocked
	case abandoned
}

/// One change, as a short update shows it.
public struct WireProgressChange: Codable, Equatable, Sendable {
	public let kind: WireProgressChangeKind
	/// The item as it is now; as it was, for `removed`.
	public let item: WireProgressItem

	public init(kind: WireProgressChangeKind, item: WireProgressItem) {
		self.kind = kind
		self.item = item
	}
}

public struct WireProgressUpdate: Codable, Equatable, Sendable {
	/// The plan it changed.
	public let plan: String
	/// In list order: status changes and additions, then removals.
	public let changes: [WireProgressChange]
	/// After the change.
	public let done: UInt32
	public let total: UInt32

	public init(plan: String, changes: [WireProgressChange], done: UInt32, total: UInt32) {
		self.plan = plan
		self.changes = changes
		self.done = done
		self.total = total
	}
}

/// A chat's Progress: one per chat with a plan in the snapshot's `progress`,
/// and the `agent_progress` event.
public struct WireAgentProgress: Codable, Equatable, Sendable {
	public let topic: String
	/// Absent when the plan was cleared or its conversation changed.
	public let progress: WireProgress?

	public init(topic: String, progress: WireProgress?) {
		self.topic = topic
		self.progress = progress
	}
}

/// On an owner message that replied to an item of the agent's Progress.
public struct WireProgressItemRef: Codable, Equatable, Sendable {
	public let plan: String
	public let item: String
	/// The item's text when the owner replied.
	public let text: String

	public init(plan: String, item: String, text: String) {
		self.plan = plan
		self.item = item
		self.text = text
	}
}

/// The Progress item a `send` replies to: the plan's `id` and the item's.
public struct WireProgressItemTarget: Codable, Equatable, Sendable {
	public let plan: String
	public let item: String

	public init(plan: String, item: String) {
		self.plan = plan
		self.item = item
	}
}

public enum WireSender: String, Codable, Equatable, Sendable {
	case agent
	case owner
}

public enum WireKind: String, Codable, Equatable, Sendable {
	case text
	case image
	/// A video, the agent's or the owner's: its one blob streams through `media`.
	case video
	/// An agent's audio file: its one blob streams through `media`.
	case audio
	/// The agent's reply read aloud: an in-memory blob, through `fetch`.
	case speech
	case voice
	case document
	case album
}

/// How a message's text is shown.
public enum WireTextFormat: String, Codable, Equatable, Sendable {
	case plain
	case markdown
	/// A question menu; `question` carries it as a card.
	case question
	/// A running turn: `responses`.
	case progress
	/// An agent's Progress as it was when created or replaced: `progress`.
	case progressCard = "progress_card"
	/// A change of an agent's Progress: `progress_update`.
	case progressUpdate = "progress_update"
	/// Literal text with `bold` ranges.
	case styled
}

/// Whether a tool call's edit went through.
public enum WireEditStatus: String, Codable, Equatable, Sendable {
	/// The call was made; its result has not arrived (agy, which never says, shows `Applied`).
	case pending
	case applied
	/// The tool refused or failed: nothing changed.
	case failed
}

/// One file's part of an edit, as a bounded unified diff.
public struct WireEditFile: Codable, Equatable, Sendable {
	public let path: String
	/// Lines added and removed in all, also those `lines` leaves out.
	public let added: UInt32
	public let removed: UInt32
	/// The file did not exist: `lines` shows only its start.
	public let new_file: Bool?
	/// `lines` stops short of the whole change.
	public let truncated: Bool?
	/// At most 40 lines, each starting with its kind: `+` added, `-` removed,
	/// a space for context, `@` for where a hunk begins (then its heading, possibly empty).
	public let lines: [String]

	public init(path: String, added: UInt32, removed: UInt32, new_file: Bool?, truncated: Bool?, lines: [String]) {
		self.path = path
		self.added = added
		self.removed = removed
		self.new_file = new_file
		self.truncated = truncated
		self.lines = lines
	}
}

/// The code change one tool call makes, live while the agent works.
public struct WireLiveEdit: Codable, Equatable, Sendable {
	/// Ties it to its tool line ([`EDIT_MARK`]): letters and digits.
	public let key: String
	public let status: WireEditStatus
	/// The files it changes, up to 6; empty in an update that only moves `status`.
	public let files: [WireEditFile]?

	public init(key: String, status: WireEditStatus, files: [WireEditFile]?) {
		self.key = key
		self.status = status
		self.files = files
	}
}

public enum WireOutcome: String, Codable, Equatable, Sendable {
	case accepted
	case rejected
}

/// What became of an owner prompt the agent accepted.
public enum WireReceipt: String, Codable, Equatable, Sendable {
	/// Not yet in the agent's input.
	case waiting
	/// The agent has it: it started a turn or joined the running one.
	case read
	/// The agent will never read it; the owner may send it again.
	case dropped
	/// The owner cancelled it before the agent had it: never sent.
	case cancelled
}

/// The sounds an agent's alert can make.
public enum WireAlertSound: String, Codable, Equatable, Sendable {
	case ping
	case chime
	case bell
	case alarm
}

public enum WireTimerState: String, Codable, Equatable, Sendable {
	case running
	case done
	case cancelled
}

/// A countdown an agent set: the alert it ends with sounds at `ends_ms`.
public struct WireTimer: Codable, Equatable, Sendable {
	/// The alert's ID, which `timer` requests name.
	public let id: String
	public let ends_ms: Int64
	public let state: WireTimerState

	public init(id: String, ends_ms: Int64, state: WireTimerState) {
		self.id = id
		self.ends_ms = ends_ms
		self.state = state
	}
}

public enum WireOriginKind: String, Codable, Equatable, Sendable {
	/// Another agent, through `vendetta agent send`.
	case agent
	/// Vendetta itself: a manager's brief and its team's updates.
	case worker
	/// A schedule's run.
	case schedule
	/// The owner's dictation.
	case dictation
	/// Another person a share lets prompt (docs/protocol.md, "People and shares"):
	/// `name` is their display name.
	case person
	/// A plugin (`plugin_prompt`): `name` is its label, such as "Changes".
	/// On a root-chat alert or timer: the plugin that sounded it, `name` its name.
	case plugin
	/// On a root-chat alert or timer: the process that sounded it, `name` its
	/// systemd unit or program.
	case process
}

public enum WireOriginViaKind: String, Codable, Equatable, Sendable {
	case app
	case terminal
	case agent
	case dictation
	case schedule
}

/// What of a person's sent a prompt: their app or terminal, dictation, a
/// schedule, or one of their agents, named.
public struct WireOriginVia: Codable, Equatable, Sendable {
	public let kind: WireOriginViaKind
	/// The agent's title, for `agent`.
	public let name: String?

	public init(kind: WireOriginViaKind, name: String?) {
		self.kind = kind
		self.name = name
	}
}

/// Who sent an owner-side message in the owner's place, or what sounded a
/// root-chat alert or timer (`plugin` or `process`).
public struct WireOrigin: Codable, Equatable, Sendable {
	public let kind: WireOriginKind
	/// What to call the sender: "Team update", the sending agent's title,
	/// or the schedule's ID.
	public let name: String?
	/// The sending agent's chat, when it has one.
	public let topic: String?
	/// For a `person`: what of theirs sent it, as their worker says; shown,
	/// never trusted for rights.
	public let via: WireOriginVia?

	public init(kind: WireOriginKind, name: String?, topic: String?, via: WireOriginVia?) {
		self.kind = kind
		self.name = name
		self.topic = topic
		self.via = via
	}
}

/// What tapping a root-chat notice opens (`Notice::target`). `kind` is
/// `"resources"` (Resources), `"project"` (`name` the project), or `"topic"`
/// (`name` the chat); any other `kind` shows the text without a tap.
public struct WireNoticeTarget: Codable, Equatable, Sendable {
	public let kind: String
	public let name: String?

	public init(kind: String, name: String?) {
		self.kind = kind
		self.name = name
	}
}

/// Extra metadata on a root-chat notice (`Message::notice`): the computer that
/// raised it and what a tap opens.
public struct WireNotice: Codable, Equatable, Sendable {
	public let computer: String?
	public let target: WireNoticeTarget?

	public init(computer: String?, target: WireNoticeTarget?) {
		self.computer = computer
		self.target = target
	}
}

/// A spoken note on a marked send, or its spoken text.
public struct WireSpoken: Codable, Equatable, Sendable {
	/// The mark it is the note of; absent for the message's own text.
	public let mark: UInt32?
	/// The recording, while the server keeps it.
	public let blob: WireBlobRef?
	/// What it said, once transcribed and sent.
	public let transcript: String?

	public init(mark: UInt32?, blob: WireBlobRef?, transcript: String?) {
		self.mark = mark
		self.blob = blob
		self.transcript = transcript
	}
}

/// A person of a shared chat: their name on this host, what a note's
/// `mentions` name, and their display name.
public struct WireNotePerson: Codable, Equatable, Sendable {
	public let name: String
	public let display_name: String
	/// This person, on a note's `by` or `mentions`.
	public let me: Bool?

	public init(name: String, display_name: String, me: Bool?) {
		self.name = name
		self.display_name = display_name
		self.me = me
	}
}

/// A note between the people of a shared chat.
public struct WireNote: Codable, Equatable, Sendable {
	public let by: WireNotePerson
	public let mentions: [WireNotePerson]

	public init(by: WireNotePerson, mentions: [WireNotePerson]) {
		self.by = by
		self.mentions = mentions
	}
}

/// A file of a group's message that this person can't open.
public struct WireGroupFile: Codable, Equatable, Sendable {
	public let mime: String
	public let size: UInt64

	public init(mime: String, size: UInt64) {
		self.mime = mime
		self.size = size
	}
}

/// What a message of a group says beside its words.
public struct WireInGroup: Codable, Equatable, Sendable {
	/// Its place in the group's chat, by which an ask names it.
	public let n: UInt64
	/// Who wrote it.
	public let by: UInt32
	/// Whom it names or answers.
	public let to: [UInt32]?
	/// It was longer: the rest is in its writer's own chat.
	public let cut: Bool?
	/// What the group calls who wrote it, for a person: they are told only who is in it now.
	public let name: String?
	/// It answers a message from before this person came.
	public let re_earlier: Bool?
	/// Its files that stay with the owner.
	public let withheld: [WireGroupFile]?
	/// How many files an agent linked in it, which stay with the owner.
	public let linked: UInt32?

	public init(n: UInt64, by: UInt32, to: [UInt32]?, cut: Bool?, name: String?, re_earlier: Bool?, withheld: [WireGroupFile]?, linked: UInt32?) {
		self.n = n
		self.by = by
		self.to = to
		self.cut = cut
		self.name = name
		self.re_earlier = re_earlier
		self.withheld = withheld
		self.linked = linked
	}
}

public struct WireMessage: Codable, Equatable, Sendable {
	public let id: String
	/// Absent for the root chat.
	public let topic: String?
	public let from: WireSender
	public let ts: Int64
	public let kind: WireKind
	public let text: String
	public let format: WireTextFormat
	public let bold: [[UInt32]]?
	/// Each separate agent response of a running turn, in order.
	public let responses: [String]?
	/// Which `responses` are the agent's thinking, by index, ascending.
	public let thinking: [UInt32]?
	/// The log rows this becomes, by their `source`: the row takes its place, and nothing is matched
	/// by words. A running turn has one for each of `responses`, `""` where there is none; that is
	/// the row of its text, and each tool line's own row has the line's key ([`EDIT_MARK`]). Each
	/// message of a final reply names the reply's one row. An owner's message names its own from before
	/// the agent gets it where the harness's bridge tells the log, else once it was read. Empty on what never becomes a row, as a notice.
	public let sources: [String]?
	/// When each of `sources` was said, as the row will have it in `ts`: by the clock of the
	/// computer the chat runs on, unlike this message's own `ts`. 0 where that is not known.
	public let said: [Int64]?
	/// The chat in the log that `sources` and `call` are of, its `LogChat::id`: a chat can get
	/// another, and what was said before that is not in it. It comes with the first of them, in a
	/// whole `edit` where they come later than the message: a `progress` event never changes it.
	public let log_chat: String?
	/// The code changes a running turn's tool calls make, live and in
	/// memory only: each `key` is the one the tool line of a `responses`
	/// entry carries ([`EDIT_MARK`]). Never sent to a device that turned live
	/// diffs off, never stored.
	public let edits: [WireLiveEdit]?
	/// The page with the turn's full uncommitted changes, `vendetta://page/diff/work-ID`,
	/// where the agent has a change to show.
	public let edits_link: String?
	/// A `progress_card`'s plan.
	public let progress: WireProgress?
	/// A `progress_update`'s change.
	public let progress_update: WireProgressUpdate?
	/// The Progress item an owner message replied to.
	public let progress_item: WireProgressItemRef?
	public let buttons: [[WireButton]]?
	public let question: WireQuestion?
	/// The answer the agent took, on its receipt.
	public let answered: WireAnswered?
	/// A permission dialog, on the message holding its buttons.
	public let approval: WireApproval?
	/// A request for a secret, on the message holding its buttons.
	public let secret: WireSecretCard?
	/// The tool call a question or a permission dialog is about, by its key, on their message (not
	/// in `approval`, which an older app would refuse whole) and on the `answered` one. The card
	/// stands after the row with that `source`, or last while there is none, and is always drawn
	/// while it is open. Once closed it goes with that row's `failed` or a `decision` row with this
	/// `call`. Absent where the harness names no call.
	public let call: String?
	/// The approval's Always allow, beside its buttons.
	public let always: WireAlwaysAllow?
	/// The approval's Deny takes the owner's words as its press's `value`, as a plan's Reject does.
	public let deny_words: Bool?
	/// The agent waits for a typed reply to this message.
	public let reply_prompt: Bool?
	public let reply_to: String?
	public let blobs: [WireBlobRef]?
	public let client_id: String?
	public let outcome: WireOutcome?
	/// Why the worker refused this owner message, on a `rejected` outcome; on
	/// a `waiting` receipt, what it waits for, where Vendetta knows it.
	public let reason: String?
	/// Whether the agent has read an accepted owner prompt; absent when
	/// untracked or unknown.
	public let receipt: WireReceipt?
	/// While it waits, the owner may cancel it: `press` with `data: "n:cancel"`.
	public let cancellable: Bool?
	public let edited: Int64?
	/// What an owner voice note said, once transcribed and submitted.
	public let transcript: String?
	/// The owner interrupted the agent's turn from the app after this message, the chat's newest then.
	public let interrupted: Bool?
	/// Read back from the agent's transcript: never unread.
	public let history: Bool?
	/// A worker's note, such as an agent reloaded for new tools, or anything
	/// a muted agent's chat gets but an approval: a message that never
	/// pushes, counts as unread, or badges.
	public let quiet: Bool?
	/// A manager's reply to a team update it did not flag, while its updates
	/// are quiet: `quiet` too. Clients fold each run of these, with the team
	/// updates that started them, into one row.
	public let routine: Bool?
	/// Web links in the text, in order and without repeats.
	public let links: [String]?
	/// Content keys: what a message says and which files it brings, by which its row in the message
	/// log is known.
	public let same: [String]?
	/// An agent's alert: clients play this sound when the message arrives
	/// live, even with notifications muted.
	public let alert: WireAlertSound?
	/// The title of the page an owner message was sent from.
	public let page: String?
	/// An agent's timer: a countdown to an alert, edited when it rings or
	/// is cancelled.
	public let timer: WireTimer?
	/// The reply's reference anchor, on the first message of each agent final
	/// reply: what `vendetta://conversation/HASH/reply/ANCHOR` names.
	public let anchor: String?
	/// The `vendetta://conversation/…` links in the text, in order and
	/// without repeats.
	public let refs: [WireRef]?
	/// Who sent an owner-side message the owner did not; absent when the
	/// owner sent it, or it is unknown.
	public let origin: WireOrigin?
	/// Extra metadata on a root-chat notice: the computer that raised it and
	/// what a tap opens.
	public let notice: WireNotice?
	/// The message's revision: 0 when sent, greater with each change, and
	/// greater across restarts. A `progress` event applies to the revision
	/// it names as its `base`.
	public let rev: UInt64?
	/// The owner's marks on the media of the message replied to.
	public let marks: [WireMark]?
	/// The media `marks` name, in first-mark order: drawn with the marks,
	/// never in the gallery.
	public let marked: [WireBlobRef]?
	/// The owner's voice in a marked send: one per spoken mark note, and one
	/// without `mark` for the message's own text.
	public let spoken: [WireSpoken]?
	/// The owner's marks on lines of plugin pages, such as a diff.
	public let page_marks: [WirePageMarkShown]?
	/// A note between the people of a shared chat, never the agent's: who
	/// wrote it and whom it mentions. Its message is `from` `owner`, with no
	/// delivery, receipt, or Resend.
	public let note: WireNote?
	/// Of a message in a group chat, which only the message log has.
	public let in_group: WireInGroup?

	public init(id: String, topic: String?, from: WireSender, ts: Int64, kind: WireKind, text: String, format: WireTextFormat, bold: [[UInt32]]?, responses: [String]?, thinking: [UInt32]?, sources: [String]?, said: [Int64]?, log_chat: String?, edits: [WireLiveEdit]?, edits_link: String?, progress: WireProgress?, progress_update: WireProgressUpdate?, progress_item: WireProgressItemRef?, buttons: [[WireButton]]?, question: WireQuestion?, answered: WireAnswered?, approval: WireApproval?, secret: WireSecretCard?, call: String?, always: WireAlwaysAllow?, deny_words: Bool?, reply_prompt: Bool?, reply_to: String?, blobs: [WireBlobRef]?, client_id: String?, outcome: WireOutcome?, reason: String?, receipt: WireReceipt?, cancellable: Bool?, edited: Int64?, transcript: String?, interrupted: Bool?, history: Bool?, quiet: Bool?, routine: Bool?, links: [String]?, same: [String]?, alert: WireAlertSound?, page: String?, timer: WireTimer?, anchor: String?, refs: [WireRef]?, origin: WireOrigin?, notice: WireNotice?, rev: UInt64?, marks: [WireMark]?, marked: [WireBlobRef]?, spoken: [WireSpoken]?, page_marks: [WirePageMarkShown]?, note: WireNote?, in_group: WireInGroup?) {
		self.id = id
		self.topic = topic
		self.from = from
		self.ts = ts
		self.kind = kind
		self.text = text
		self.format = format
		self.bold = bold
		self.responses = responses
		self.thinking = thinking
		self.sources = sources
		self.said = said
		self.log_chat = log_chat
		self.edits = edits
		self.edits_link = edits_link
		self.progress = progress
		self.progress_update = progress_update
		self.progress_item = progress_item
		self.buttons = buttons
		self.question = question
		self.answered = answered
		self.approval = approval
		self.secret = secret
		self.call = call
		self.always = always
		self.deny_words = deny_words
		self.reply_prompt = reply_prompt
		self.reply_to = reply_to
		self.blobs = blobs
		self.client_id = client_id
		self.outcome = outcome
		self.reason = reason
		self.receipt = receipt
		self.cancellable = cancellable
		self.edited = edited
		self.transcript = transcript
		self.interrupted = interrupted
		self.history = history
		self.quiet = quiet
		self.routine = routine
		self.links = links
		self.same = same
		self.alert = alert
		self.page = page
		self.timer = timer
		self.anchor = anchor
		self.refs = refs
		self.origin = origin
		self.notice = notice
		self.rev = rev
		self.marks = marks
		self.marked = marked
		self.spoken = spoken
		self.page_marks = page_marks
		self.note = note
		self.in_group = in_group
	}
}

/// A running turn's change that only touches its end, sent instead of a full
/// `edit`: the responses from `from` on are replaced by `responses`, with
/// their content keys in `same`. It applies to a held copy whose `rev` is
/// `base` and makes it `rev`; any other copy asks for the message with
/// `get_message`.
public struct WireProgressDelta: Codable, Equatable, Sendable {
	/// Absent for the root chat.
	public let topic: String?
	public let id: String
	public let base: UInt64
	public let rev: UInt64
	/// The index of the first response replaced; the count when only appending.
	public let from: UInt32
	public let responses: [String]
	/// The content keys of `responses`, one each.
	public let same: [String]
	/// The `sources` of `responses`, one each; empty where none has one.
	public let sources: [String]?
	/// The `said` of `responses`, one each, as `sources`.
	public let said: [Int64]?
	/// Every response that is thinking, by index, ascending.
	public let thinking: [UInt32]?
	/// The message's web links and references after the change, in full.
	public let links: [String]?
	public let refs: [WireRef]?
	/// The live edits that are new or changed, each replacing the held one
	/// with its `key`; an update with no `files` changes only its status.
	public let edits: [WireLiveEdit]?
	public let edits_link: String?
	public let edited: Int64

	public init(topic: String?, id: String, base: UInt64, rev: UInt64, from: UInt32, responses: [String], same: [String], sources: [String]?, said: [Int64]?, thinking: [UInt32]?, links: [String]?, refs: [WireRef]?, edits: [WireLiveEdit]?, edits_link: String?, edited: Int64) {
		self.topic = topic
		self.id = id
		self.base = base
		self.rev = rev
		self.from = from
		self.responses = responses
		self.same = same
		self.sources = sources
		self.said = said
		self.thinking = thinking
		self.links = links
		self.refs = refs
		self.edits = edits
		self.edits_link = edits_link
		self.edited = edited
	}
}

/// A client's request for a message's current copy, when a `progress` event
/// does not apply to the copy it holds.
public struct WireGetMessage: Codable, Equatable, Sendable {
	/// Absent for the root chat.
	public let topic: String?
	public let id: String

	public init(topic: String?, id: String) {
		self.topic = topic
		self.id = id
	}
}

/// What became of an owner's message, by its ID alone, as the server may no
/// longer hold the message: the `receipt` event, and each entry of a
/// snapshot's `waiting`.
public struct WireMessageReceipt: Codable, Equatable, Sendable {
	/// Absent for the root chat.
	public let topic: String?
	public let id: String
	/// Absent when nobody knows any more.
	public let receipt: WireReceipt?
	/// As the message's own.
	public let cancellable: Bool?
	/// What a waiting one waits for, as the message's own.
	public let reason: String?

	public init(topic: String?, id: String, receipt: WireReceipt?, cancellable: Bool?, reason: String?) {
		self.topic = topic
		self.id = id
		self.receipt = receipt
		self.cancellable = cancellable
		self.reason = reason
	}
}

/// The reply to `get_message`, to that connection alone and without `seq`:
/// the message as it is now, absent when the server no longer holds it.
public struct WireMessageCopy: Codable, Equatable, Sendable {
	/// Absent for the root chat.
	public let topic: String?
	public let id: String
	public let message: WireMessage?

	public init(topic: String?, id: String, message: WireMessage?) {
		self.topic = topic
		self.id = id
		self.message = message
	}
}

/// Whether another person's worker answers.
public enum WirePeerState: String, Codable, Equatable, Sendable {
	case linked
	/// What it shows is the last it reported, and it takes no input.
	case unreachable
}

/// Whether a project sandbox can be reached (docs/sandboxes.md).
public enum WireSandboxState: String, Codable, Equatable, Sendable {
	case running
	/// Its container is stopped: its conversations are exited until resumed.
	case stopped
	/// Its container runs but Vendetta cannot reach it: the state shown is the
	/// last one reported, and the agent takes no input until it is back.
	case unreachable
	/// The container runtime cannot be used.
	case unavailable
	/// Its container is being made again on a new image, its volumes kept.
	case updating
}

/// The project sandbox an agent runs in; absent for the host's own.
public struct WireAgentSandbox: Codable, Equatable, Sendable {
	public let name: String
	public let state: WireSandboxState

	public init(name: String, state: WireSandboxState) {
		self.name = name
		self.state = state
	}
}

public struct WireGroup: Codable, Equatable, Sendable {
	public let id: String
	public let name: String
	/// A project another person shares: their display name.
	public let shared_by: String?
	/// A project another person shares: whether their worker answers, from
	/// its chats or, with none yet, from the share.
	public let shared_state: WirePeerState?
	/// The project's sandbox, when it is a sandbox project.
	public let sandbox: WireAgentSandbox?
	/// The project record this group is (`agents projects`' `id`), by which
	/// groups are keyed; absent for another person's shared project, whose
	/// ids are theirs.
	public let project_id: String?

	public init(id: String, name: String, shared_by: String?, shared_state: WirePeerState?, sandbox: WireAgentSandbox?, project_id: String?) {
		self.id = id
		self.name = name
		self.shared_by = shared_by
		self.shared_state = shared_state
		self.sandbox = sandbox
		self.project_id = project_id
	}
}

/// A project another person shares with this one, in full.
public struct WireSharedFrom: Codable, Equatable, Sendable {
	/// The sharer's display name.
	public let by: String
	public let state: WirePeerState

	public init(by: String, state: WirePeerState) {
		self.by = by
		self.state = state
	}
}

/// Someone this person shares the project with.
public struct WireShareTo: Codable, Equatable, Sendable {
	public let id: String
	/// Their display name.
	public let name: String

	public init(id: String, name: String) {
		self.id = id
		self.name = name
	}
}

/// A provider whose login an agent runs on: its harness's own, or the
/// coordinator's through its proxy (#370).
public enum WireLoginProvider: String, Codable, Equatable, Sendable {
	/// Anthropic's Claude login.
	case claude
	/// The ChatGPT login Codex uses.
	case codex
	/// The Google login Antigravity uses.
	case google
	/// The harness's own login or provider config (its `/login`): its
	/// source is always `own`.
	case native
}

/// Where a Claude login comes from: this worker's own, or the coordinator's.
public enum WireLoginSource: String, Codable, Equatable, Sendable {
	case own
	case coordinator
}

/// A login: a provider and where it comes from. `agents create`'s
/// `login` (the one a new agent starts on), a running agent's `login` and
/// `logins` in `agents info`.
public struct WireAgentLogin: Codable, Equatable, Sendable {
	public let provider: WireLoginProvider
	public let source: WireLoginSource

	public init(provider: WireLoginProvider, source: WireLoginSource) {
		self.provider = provider
		self.source = source
	}
}

/// A login a new agent of a harness can start on here.
public struct WireLaunchLogin: Codable, Equatable, Sendable {
	public let provider: WireLoginProvider
	public let source: WireLoginSource
	/// What the Login row calls a harness's own login ("omp's own login");
	/// it words the others by the place's computer ("Claude on desk").
	public let label: String
	/// The coordinator has none, so it falls to this computer's own, which
	/// has none either: the row says "signed out" beside it.
	public let signed_out: Bool?

	public init(provider: WireLoginProvider, source: WireLoginSource, label: String, signed_out: Bool?) {
		self.provider = provider
		self.source = source
		self.label = label
		self.signed_out = signed_out
	}
}

/// A login a placement rule denies, and why.
public struct WireDeniedLogin: Codable, Equatable, Sendable {
	public let provider: WireLoginProvider
	public let source: WireLoginSource
	public let reason: String

	public init(provider: WireLoginProvider, source: WireLoginSource, reason: String) {
		self.provider = provider
		self.source = source
		self.reason = reason
	}
}

/// What placement rules deny one harness on one place (`options.placement`).
public struct WirePlacementVerdict: Codable, Equatable, Sendable {
	/// Set: the harness may not start there, saying why.
	public let reason: String?
	/// The logins it may not start on there.
	public let logins: [WireDeniedLogin]?
	/// What a start there takes when it differs from the harness's
	/// `default_login`.
	public let default_login: WireAgentLogin?

	public init(reason: String?, logins: [WireDeniedLogin]?, default_login: WireAgentLogin?) {
		self.reason = reason
		self.logins = logins
		self.default_login = default_login
	}
}

/// The `vendetta.toml` that declares an agent: always running, paused by a
/// stop, failed after a crash loop until the owner starts it; one whose file
/// lets it stop while idle is idle-stopped until something prompts it.
public struct WireDeclared: Codable, Equatable, Sendable {
	/// The project folder.
	public let folder: String
	/// The worker that runs the file: `start_declared` takes it as `at`.
	public let worker: String?
	/// Its id in the file.
	public let id: String
	public let paused: Bool
	/// Stopped while idle: a prompt, schedule, or team update starts it.
	public let idle_stopped: Bool
	/// Why it failed: `crash_loop`, `start_uncertain` or `conversation_gone`.
	public let failed: String?

	public init(folder: String, worker: String?, id: String, paused: Bool, idle_stopped: Bool, failed: String?) {
		self.folder = folder
		self.worker = worker
		self.id = id
		self.paused = paused
		self.idle_stopped = idle_stopped
		self.failed = failed
	}
}

public enum WireProjectFileState: String, Codable, Equatable, Sendable {
	/// Waiting for the owner to trust its folder: nothing in it runs.
	case untrusted
	/// It does not check: nothing changed from it.
	case invalid
	/// Trusted, but gone or empty, as a branch switch leaves it: what it
	/// declared runs on as it was.
	case missing
	case trusted
}

public enum WireDeclaredState: String, Codable, Equatable, Sendable {
	case running
	case starting
	/// Waiting to start, or to start again after an exit.
	case waiting
	/// The owner stopped it; `start_declared` starts it.
	case paused
	/// Stopped while idle, as its file allows: a prompt, schedule, or team
	/// update starts it, as does `start_declared`.
	case idleStopped = "idle_stopped"
	/// It kept exiting, or its start is uncertain; `start_declared` starts it.
	case failed
	/// An old conversation left running unmanaged after its file changed.
	case superseded
	/// Added to a trusted file since it was trusted: waits for the owner.
	case awaitingApproval = "awaiting_approval"
	/// Its folder is not trusted.
	case untrusted
}

/// One agent a project file declares.
public struct WireDeclaredAgent: Codable, Equatable, Sendable {
	public let id: String
	public let name: String?
	public let state: WireDeclaredState
	public let reason: String?
	public let conversation_key: String?
	/// The id of its declared manager in the same file; absent at the top.
	public let manager: String?
	public let provider: String
	public let model: String?
	public let effort: String?
	/// It leads a team.
	public let manages: Bool?

	public init(id: String, name: String?, state: WireDeclaredState, reason: String?, conversation_key: String?, manager: String?, provider: String, model: String?, effort: String?, manages: Bool?) {
		self.id = id
		self.name = name
		self.state = state
		self.reason = reason
		self.conversation_key = conversation_key
		self.manager = manager
		self.provider = provider
		self.model = model
		self.effort = effort
		self.manages = manages
	}
}

/// A schedule a project file declares: when it runs and what it starts,
/// never its prompt.
public struct WireFileSchedule: Codable, Equatable, Sendable {
	/// Its id in the file.
	public let id: String
	public let cron: String?
	public let at: String?
	public let timezone: String?
	/// The declared agent it prompts; absent when it starts `provider` in
	/// `cwd`, new each run or, with `reuse`, its first run's conversation.
	public let agent: String?
	public let provider: String
	public let reuse: Bool?
	/// The folder it starts in, absolute: the file's `cwd` resolved inside
	/// the project folder. Absent when it prompts a declared agent.
	public let cwd: String?

	public init(id: String, cron: String?, at: String?, timezone: String?, agent: String?, provider: String, reuse: Bool?, cwd: String?) {
		self.id = id
		self.cron = cron
		self.at = at
		self.timezone = timezone
		self.agent = agent
		self.provider = provider
		self.reuse = reuse
		self.cwd = cwd
	}
}

/// An agent, schedule, or workflow a trusted project file added, waiting for approval.
public struct WirePendingItem: Codable, Equatable, Sendable {
	/// `agent`, `schedule`, or `workflow`.
	public let kind: String
	public let id: String
	/// What approving it starts: the agent, or the schedule.
	public let agent: WireDeclaredAgent?
	public let schedule: WireFileSchedule?

	public init(kind: String, id: String, agent: WireDeclaredAgent?, schedule: WireFileSchedule?) {
		self.kind = kind
		self.id = id
		self.agent = agent
		self.schedule = schedule
	}
}

/// A project's `vendetta.toml`, as `project_files` lists it.
public struct WireProjectFile: Codable, Equatable, Sendable {
	public let folder: String
	/// The worker that runs it, whose folder that is: `trust_project`,
	/// `approve_project_item`, and `start_declared` take it back as `at`.
	public let worker: String?
	public let project: String
	/// The file's content hash, which `trust_project` and
	/// `approve_project_item` take back as what the owner was shown.
	public let hash: String?
	public let state: WireProjectFileState
	/// Whether its folder is trusted. A file that does not check is
	/// `untrusted` with an `error` in an untrusted folder, which nobody can
	/// trust until it checks, and `invalid` in a trusted one, which the owner
	/// can untrust; `missing` is always trusted. Offer Trust only when it is
	/// false and there is no `error`, and Untrust only when it is true.
	public let trusted: Bool?
	/// Why it is invalid.
	public let error: String?
	/// Its agents; the overview leaves them out.
	public let agents: [WireDeclaredAgent]?
	/// Its schedules: the file's as `hash` names it when it checks, else
	/// those in effect.
	public let schedules: [WireFileSchedule]?
	/// The owner's installed workflows it applies to its agents, by name.
	public let workflows: [String]?
	/// Agents, schedules, and workflows added to the trusted file since it was
	/// trusted: none runs until the owner approves it (`approve_project_item`).
	public let pending: [WirePendingItem]?

	public init(folder: String, worker: String?, project: String, hash: String?, state: WireProjectFileState, trusted: Bool?, error: String?, agents: [WireDeclaredAgent]?, schedules: [WireFileSchedule]?, workflows: [String]?, pending: [WirePendingItem]?) {
		self.folder = folder
		self.worker = worker
		self.project = project
		self.hash = hash
		self.state = state
		self.trusted = trusted
		self.error = error
		self.agents = agents
		self.schedules = schedules
		self.workflows = workflows
		self.pending = pending
	}
}

/// The worker of the coordinator an agent runs on, when it is another's.
public struct WireTopicWorker: Codable, Equatable, Sendable {
	public let id: String
	public let name: String

	public init(id: String, name: String) {
		self.id = id
		self.name = name
	}
}

/// What an agent is doing, from the router's leading status symbol.
public enum WireTopicState: String, Codable, Equatable, Sendable {
	case approval
	case question
	case running
	/// Its turn ended on its provider's usage limit; `limit_resets_ms` says
	/// when that resets, where known.
	case limited
	case idle
	/// Started, and its provider has yet to report anything.
	case starting
	/// An idle manager with an agent beneath it, at any depth, still working;
	/// idle wherever a turn's end or what may be sent is decided.
	case teamWorking = "team_working"
	case unknown
	case exited
}

/// The member an idle manager's team waits for or works through, and what it needs.
public struct WireTopicMember: Codable, Equatable, Sendable {
	/// Its chat, which clients open on a tap; absent where none is listed.
	public let topic: String?
	public let state: WireTopicState
	/// Who and what in words, as clients show it: "Spawn check codex needs a sign-in".
	public let text: String

	public init(topic: String?, state: WireTopicState, text: String) {
		self.topic = topic
		self.state = state
		self.text = text
	}
}

/// A chat's picture: exactly one of an emoji or an image.
public struct WireAvatar: Codable, Equatable, Sendable {
	public let emoji: String?
	/// A blob ID `fetch` returns: a square JPEG, PNG, or WebP.
	public let image: String?
	/// The image is one Vendetta drew for the conversation (a `gen-` ID,
	/// whose bytes never change), not one the owner set: the chat offers no
	/// Remove for it.
	public let generated: Bool?

	public init(emoji: String?, image: String?, generated: Bool?) {
		self.emoji = emoji
		self.image = image
		self.generated = generated
	}
}

/// One tool call, as a terminal agent shows it: `⏺ Bash(cargo test)`.
public struct WireToolCall: Codable, Equatable, Sendable {
	public let name: String
	/// Its most telling input, shortened to one line.
	public let detail: String?
	/// Its result arrived: no call is open, and this was the turn's newest.
	public let done: Bool?

	public init(name: String, detail: String?, done: Bool?) {
		self.name = name
		self.detail = detail
		self.done = done
	}
}

public enum WireSubagentStatus: String, Codable, Equatable, Sendable {
	case pending
	case running
	/// Waiting on a permission dialog or its parent.
	case waiting
}

/// A subagent working for a chat's agent, as its harness lists it.
public struct WireSubagent: Codable, Equatable, Sendable {
	/// Its harness's id, stable while it runs.
	public let id: String
	/// Its task, as the call that started it described it.
	public let description: String
	public let status: WireSubagentStatus
	/// Its agent type, such as `Explore`.
	public let kind: String?
	public let name: String?
	public let model: String?
	/// When it started, for its running time.
	public let started_ms: Int64?
	/// What its harness says it is doing, when that differs from its task.
	public let activity: String?
	/// Its calls in flight, oldest first, or with none open its newest, done.
	public let tools: [WireToolCall]?

	public init(id: String, description: String, status: WireSubagentStatus, kind: String?, name: String?, model: String?, started_ms: Int64?, activity: String?, tools: [WireToolCall]?) {
		self.id = id
		self.description = description
		self.status = status
		self.kind = kind
		self.name = name
		self.model = model
		self.started_ms = started_ms
		self.activity = activity
		self.tools = tools
	}
}

/// A page pinned to a chat, as its file now is.
public struct WirePin: Codable, Equatable, Sendable {
	/// The page's file name without `.html`; it stays the same as the agent
	/// rewrites the page.
	public let page: String
	/// The page's `<title>`, or its file name made readable.
	public let title: String
	/// The blob ID `fetch` returns the page's current content for.
	public let blob: String

	public init(page: String, title: String, blob: String) {
		self.page = page
		self.title = title
		self.blob = blob
	}
}

/// Background work that keeps a chat's ended turn running.
public struct WireTopicBackground: Codable, Equatable, Sendable {
	/// The jobs left running, servers not counted.
	public let jobs: UInt32
	/// When the turn ended.
	public let since_ms: Int64

	public init(jobs: UInt32, since_ms: Int64) {
		self.jobs = jobs
		self.since_ms = since_ms
	}
}

/// The build of its harness a chat's agent runs, and the one a restart moves
/// it to, each where its file names a version.
public struct WireStaleBuild: Codable, Equatable, Sendable {
	public let running: String?
	public let installed: String?

	public init(running: String?, installed: String?) {
		self.running = running
		self.installed = installed
	}
}

/// How far the deletion of a chat is that waits for its computer.
public enum WireDeletionState: String, Codable, Equatable, Sendable {
	/// Its computer is off: it can be taken back.
	case waits
	/// Its computer was asked, and is deleting it.
	case sent
	/// Its computer kept it, and nothing was deleted.
	case refused
}

/// The owner's deletion of a chat whose computer was off.
public struct WireTopicDeletion: Codable, Equatable, Sendable {
	public let state: WireDeletionState
	/// Its computer's name.
	public let computer: String?
	/// Why its computer kept it, once `refused`: a sentence without its full stop.
	public let reason: String?

	public init(state: WireDeletionState, computer: String?, reason: String?) {
		self.state = state
		self.computer = computer
		self.reason = reason
	}
}

/// A chat's place in the log.
public struct WireChatInLog: Codable, Equatable, Sendable {
	/// Its computer, as `computers` names it; empty for one with no coordinator.
	public let worker: String
	/// `LogChat::id`.
	public let chat: String

	public init(worker: String, chat: String) {
		self.worker = worker
		self.chat = chat
	}
}

/// Why a chat may lack messages (`Topic::lacks`): one from before the server started, which the
/// message log has nothing of.
public enum WireTopicLacks: String, Codable, Equatable, Sendable {
	/// The server does not know yet whether the log has it.
	case loading
	/// The log does not have it yet; its conversation may still be read.
	case unsaved
	/// The log has nothing of it, and its computer (`Topic::worker`) is away: whether it has the
	/// conversation can't be known until it is back.
	case away
	/// No worker has its conversation any more.
	case missing
	/// The log of its computer can't be read, so whether it has the chat is not known.
	case unreadable
	/// The chat has no agent: the one started for it is gone, or was never joined to it.
	case unconnected
}

/// The checkout a chat's agent works in: its project's chats are grouped
/// by it.
public struct WireTopicCheckout: Codable, Equatable, Sendable {
	/// `host` or a project sandbox's name.
	public let place: String
	public let path: String
	/// Its folder's name, as lists show it.
	public let name: String
	/// The branch it has out, a detached one's short commit; absent when
	/// unread.
	public let branch: String?
	/// The agent's own folder in it, the home folder written `~`, as rows
	/// show it beside the branch.
	public let cwd: String?

	public init(place: String, path: String, name: String, branch: String?, cwd: String?) {
		self.place = place
		self.path = path
		self.name = name
		self.branch = branch
		self.cwd = cwd
	}
}

/// Where a new agent's start is.
public enum WireStartPhase: String, Codable, Equatable, Sendable {
	/// The worker is starting its process.
	case launching
	/// Its process runs and does not take input yet.
	case waiting
	/// A provider dialog in its terminal waits for the owner, such as
	/// trusting the folder; `reason` says which.
	case needsYou = "needs_you"
	/// It did not start; `reason` says why, and `retry` whether Retry is offered.
	case failed
}

/// A kind of run: a machine a plugin starts at a service for the agents on
/// it, gone with the last of them. Its words and mark are the plugin's.
public struct WireRunKind: Codable, Equatable, Sendable {
	/// What its places are named after: `KIND`, and `KIND-NAME` for one run.
	public let kind: String
	/// "Acme run": a new one is a "New Acme run".
	public let name: String
	/// Its mark in a terminal: one Nerd Font glyph.
	public let glyph: String
	/// Its mark elsewhere, in one colour, drawn in the text's: an SVG.
	public let svg: String
	/// The same as a 96×96 PNG, base64.
	public let png: String

	public init(kind: String, name: String, glyph: String, svg: String, png: String) {
		self.kind = kind
		self.name = name
		self.glyph = glyph
		self.svg = svg
		self.png = png
	}
}

/// A new agent's start, on its chat until the agent is ready.
public struct WireStart: Codable, Equatable, Sendable {
	public let phase: WireStartPhase
	/// The sentence to show: what waits on the owner, or why it failed.
	public let reason: String?
	/// When this phase began.
	public let since_ms: Int64
	/// While `launching`, what its place is made with first: the step it is
	/// on, one of `steps` (docs/protocol.md, "Jobs").
	public let step: String?
	public let steps: [String]?
	/// Where the agent will run, as its chat will name it: a worker, a
	/// sandbox (`WORKER/SANDBOX`, `SANDBOX` off a coordinator), or a run once
	/// it has a name; none for this computer's own. It stays once failed.
	public let place: String?
	/// The kind of the run made for it.
	public let run: WireRunKind?
	/// `agents retry {topic}` runs the start again; only while failed.
	public let retry: Bool?
	/// A manager's start, which reports no `waiting` or `needs_you`.
	public let manager: Bool?

	public init(phase: WireStartPhase, reason: String?, since_ms: Int64, step: String?, steps: [String]?, place: String?, run: WireRunKind?, retry: Bool?, manager: Bool?) {
		self.phase = phase
		self.reason = reason
		self.since_ms = since_ms
		self.step = step
		self.steps = steps
		self.place = place
		self.run = run
		self.retry = retry
		self.manager = manager
	}
}

/// Why a chat settled.
public enum WireSettledWhy: String, Codable, Equatable, Sendable {
	/// The owner settled it.
	case manual
	/// Its pull request merged.
	case prMerged = "pr_merged"
	/// Its pull request closed unmerged.
	case prClosed = "pr_closed"
	/// The owner read the final reply of an agent that exited with nothing uncommitted.
	case read
	/// It sat idle for `[app] settle_after`.
	case idle
}

/// A settled chat: when it settled and why.
public struct WireSettled: Codable, Equatable, Sendable {
	public let at_ms: Int64
	public let why: WireSettledWhy

	public init(at_ms: Int64, why: WireSettledWhy) {
		self.at_ms = at_ms
		self.why = why
	}
}

/// Where a pull request stands.
public enum WirePullState: String, Codable, Equatable, Sendable {
	case open
	case merged
	/// Closed without merging.
	case closed
}

/// A chat's pull request.
public struct WireTopicPull: Codable, Equatable, Sendable {
	public let number: UInt32
	public let state: WirePullState

	public init(number: UInt32, state: WirePullState) {
		self.number = number
		self.state = state
	}
}

/// What a row shows of its agent's work in git: the lines its open change
/// adds and removes (else its newest change's), and its pull request.
public struct WireTopicGit: Codable, Equatable, Sendable {
	public let added: UInt32
	public let removed: UInt32
	public let pr: WireTopicPull?

	public init(added: UInt32, removed: UInt32, pr: WireTopicPull?) {
		self.added = added
		self.removed = removed
		self.pr = pr
	}
}

/// A group's member, also one that left.
public struct WireGroupMember: Codable, Equatable, Sendable {
	/// Never another's in this group.
	public let no: UInt32
	/// What the group calls it.
	public let name: String
	/// Its own chat; absent while there is none.
	public let topic: String?
	/// Absent for a person.
	public let harness: String?
	public let left: Bool?
	/// Something asked of it waits or runs.
	public let busy: Bool?
	/// What holds that up: `working` (on something else), `question` and `approval` (its own chat
	/// has the card), `limit`, `exited`, `cleared` or `no_input`. A person is told only `turn` (it
	/// has not begun) and `owner` (it asks its owner something).
	public let waits_for: String?
	/// When the usage limit it waits for ends, where known.
	public let resets_ms: Int64?

	public init(no: UInt32, name: String, topic: String?, harness: String?, left: Bool?, busy: Bool?, waits_for: String?, resets_ms: Int64?) {
		self.no = no
		self.name = name
		self.topic = topic
		self.harness = harness
		self.left = left
		self.busy = busy
		self.waits_for = waits_for
		self.resets_ms = resets_ms
	}
}

/// A person of the host in a group.
public struct WireGroupPerson: Codable, Equatable, Sendable {
	/// Never another's or a member's in this group.
	public let no: UInt32
	/// What the group calls them.
	public let name: String
	/// Their name in the list of people here; for the owner alone, absent for one of another computer.
	public let person: String?
	public let left: Bool?

	public init(no: UInt32, name: String, person: String?, left: Bool?) {
		self.no = no
		self.name = name
		self.person = person
		self.left = left
	}
}

/// One member asked by one message.
public struct WireGroupAsk: Codable, Equatable, Sendable {
	/// The place of the message in the group's chat (`InGroup::n`).
	public let row: UInt64
	/// Who asks.
	public let from: UInt32
	public let member: UInt32
	/// `waiting`, `held` (the owner lets it answer), `given`, `answered`, `own_chat` (it answered in
	/// its own chat alone), `unanswered`, `cancelled` or `may_have_arrived`.
	public let state: String
	/// Why it ended without an answer: `owner` or `author` (who took it back), `stopped`, `outdated`,
	/// `left`, `lost`, `interrupted`, `error`, `exited`, `cleared`, `not_started`, `moved` or
	/// `deleted`; for a person `failed` stands for the most of them.
	public let why: String?
	/// It can be asked again.
	public let again: Bool?

	public init(row: UInt64, from: UInt32, member: UInt32, state: String, why: String?, again: Bool?) {
		self.row = row
		self.from = from
		self.member = member
		self.state = state
		self.why = why
		self.again = again
	}
}

/// A group as it is now.
public struct WireTopicGroup: Codable, Equatable, Sendable {
	/// The number of who reads it here: 0 for the owner, else a person of the host, who changes
	/// nobody in it and is told of no other's asks.
	public let you: UInt32?
	/// For the owner also those that left, by which their messages are named.
	public let members: [WireGroupMember]?
	/// The people beside the owner, for the owner also those that left.
	public let people: [WireGroupPerson]?
	/// Who was asked in its newest messages, and in any older one all that waits, runs or is held.
	public let asks: [WireGroupAsk]?
	/// The sandbox its agents work in; absent for one of agents outside every sandbox.
	public let sandbox: String?
	/// For the owner, whom the project its agents work in is shared with, by display name: they read
	/// those agents' own chats, with what the group asks them.
	public let read_by: [String]?
	/// Who keeps the group can't be reached: a message waits on the device, and nothing else can
	/// be done with it.
	public let away: Bool?
	/// Why it is away for longer, as a sentence: it can't go to the coordinator.
	public let rests: String?
	/// Why nothing can be done with it but deleting it, as a sentence.
	public let out_of_use: String?

	public init(you: UInt32?, members: [WireGroupMember]?, people: [WireGroupPerson]?, asks: [WireGroupAsk]?, sandbox: String?, read_by: [String]?, away: Bool?, rests: String?, out_of_use: String?) {
		self.you = you
		self.members = members
		self.people = people
		self.asks = asks
		self.sandbox = sandbox
		self.read_by = read_by
		self.away = away
		self.rests = rests
		self.out_of_use = out_of_use
	}
}

/// An agent chat.
public struct WireTopic: Codable, Equatable, Sendable {
	public let id: String
	/// The agent's name, without status symbols, icons, or the project.
	public let title: String
	public let state: WireTopicState
	public let group: String?
	public let master: Bool
	/// The agent manages a team: the chats whose `managers` name it.
	public let manager: Bool
	/// On a manager's chat: its replies to team updates alert the owner as
	/// any reply does (its own Manager updates setting, else the global one);
	/// absent on any other chat.
	public let team_updates: Bool?
	/// The chats of the managers whose teams this agent is in, oldest first.
	public let managers: [String]?
	/// On an idle or team-working manager's chat: the member its team waits for or works
	/// through, at any depth; live state, never history.
	public let team_member: WireTopicMember?
	/// The newest message read on any device.
	public let read: String
	public let created_ms: Int64
	/// The picture the owner chose, shown in place of the chat's initials.
	public let avatar: WireAvatar?
	/// The tool calls the running agent has started and not yet finished,
	/// oldest first, or with none open the turn's newest, done: live state,
	/// never history.
	public let tools: [WireToolCall]?
	/// The agent's subagents its harness lists as working, oldest started
	/// first, whatever the chat's state (background ones outlive a turn):
	/// live state, never history.
	public let subagents: [WireSubagent]?
	/// The pages pinned to this chat, in the order they were pinned.
	public let pins: [WirePin]?
	/// The agent is muted: its chat notifies no one, but for its alerts.
	public let muted: Bool
	/// The owner keeps the conversation: auto-delete never removes it.
	public let kept: Bool
	/// It goes once idle for the server's `ephemeral_after_ms`; its
	/// `deletes_ms`, live or stopped, is when, while it stays idle.
	public let ephemeral: Bool
	/// Its session reloads for new tools the admin shared once it is idle;
	/// live state, never history.
	public let reload_pending: Bool
	/// When its agent's status was last reported, while it reports no more
	/// (its harness's native bridge stopped): its state is stale since then; live
	/// state, never history.
	public let stale_ms: Int64?
	/// While `limited`: when its provider's usage limit resets, where its
	/// harness knows; live state, never history.
	public let limit_resets_ms: Int64?
	/// While `running` only for background work its ended turn left (sub-agents,
	/// shells, tasks; not servers): clients show it as background work since the
	/// turn ended, never as a running turn; live state, never history.
	public let background: WireTopicBackground?
	/// The commands, watchers, servers and other tasks its agent runs in the
	/// background now, in a turn or after it; not its `subagents`. `agent_jobs`
	/// tells of them; live state, never history.
	public let running_jobs: UInt32?
	/// While `running` a turn (not `background`): when the turn began, by the
	/// worker, so its elapsed time reads the same on every client and open;
	/// live state, never history.
	public let turn_started_ms: Int64?
	/// Its harness's permission mode (`default`, `plan`, …) as it reports it,
	/// for the composer; absent where the harness reports none.
	public let permission_mode: String?
	/// Its agent runs without a terminal: no pane to attach to or view.
	/// Live state, never history.
	public let headless: Bool?
	/// When the model or effort its agent's next prompt runs with last changed, or
	/// its context was compacted: a client that shows them reads `info` again when
	/// this moves; live state, never history.
	public let choice_ms: Int64?
	/// While its agent compacts its conversation, as its harness says: when that
	/// began. Clients say "Compacting…" where they show it at work, whatever its
	/// `state`; its messages stay as they are. Live state, never history.
	public let compacting_ms: Int64?
	/// When the owner's Stop reached its agent, while it has not exited: clients
	/// show it stopping, and Force stop (`agents force_stop`) once
	/// `FORCE_STOP_AFTER_MS` passed; live state, never history.
	public let stopping_ms: Int64?
	/// Its agent runs an older build of its harness than a launch starts now:
	/// clients show "update available" with Restart (`agents restart`); live
	/// state, never history.
	public let stale_build: WireStaleBuild?
	/// The owner deleted it while its computer was off, and it stays until that computer is back:
	/// clients say so (`TopicDeletion::says`) and take it back (`agents take_back_deletion`);
	/// live state, never history.
	public let deletion: WireTopicDeletion?
	/// The chat is kept in the message log: an app draws it from there, and of what comes live only
	/// what is not a row yet. Absent, it is drawn from its messages, which are those since the
	/// server started: the log has nothing of it yet, or no more.
	public let log: WireChatInLog?
	/// The same of a chat someone shares, in their log: of its rows an app keeps nothing on the device.
	public let shared_log: WireChatInLog?
	/// Why its messages from before the server started are not there, while the message log has
	/// nothing of it. Clients say so, never show an empty chat; live state, never history. A reason
	/// a reader does not know is none.
	public let lacks: WireTopicLacks?
	/// Its agent exited and its conversation can't continue (its saved
	/// conversation or project is gone): why, as a sentence. Clients show it
	/// with Delete in place of the composer; live state, never history.
	public let ended: String?
	/// When auto-delete will remove this stopped conversation; absent while
	/// it is live, kept, otherwise exempt, or auto-delete is off.
	public let deletes_ms: Int64?
	/// The project sandbox the agent runs in; absent for the host's own.
	public let sandbox: WireAgentSandbox?
	/// Another worker of the coordinator runs the agent; absent for the
	/// server's own (docs/app-protocol.md, "Workers").
	public let worker: WireTopicWorker?
	/// The checkout or worktree its agent works in, by which a project's
	/// chats are grouped; absent in Chats and for another person's.
	public let checkout: WireTopicCheckout?
	/// The project file that declares the agent; absent for any other.
	public let declared: WireDeclared?
	/// Another person shares this chat; absent for one's own.
	public let shared: WireSharedFrom?
	/// Who this chat is shared with.
	public let shares: [WireShareTo]?
	/// A new agent's start, until it is ready: clients show it in place of
	/// the agent's state, and queue what the owner writes meanwhile.
	public let start: WireStart?
	/// The hash of the chat's conversation, as `vendetta://conversation/HASH`
	/// names it; a session's copies in other places share it, so only links
	/// go by it. Absent while none is bound.
	public let conversation: String?
	/// The chat's conversation in its own place, which no copy of its session
	/// elsewhere shares; every endpoint of a coordinator's fleet names it alike,
	/// though each gives the chat its own `id`. A client finds a chat an alert names, or
	/// one listed late, by this, and what acts on one chat names it by
	/// this. It changes when the worker joins or leaves a coordinator. Absent
	/// while none is bound.
	public let fleet_key: String?
	/// The harness provider ID (`claude`, `codex`, `omp`, `opencode`, …); absent while unbound.
	public let provider: String?
	/// While the owner has snoozed the chat: when it comes back, unless a
	/// question, an approval, an error or a new reply wakes it first. The
	/// owner's, the same on every device; absent once it wakes.
	public let snoozed_until_ms: Int64?
	/// While the chat is settled (done with, never stopped or deleted): when
	/// and why. The owner's, the same on every device; absent once any new
	/// event brings it back.
	public let settled: WireSettled?
	/// What its agent's changes add up to and its pull request, where the
	/// worker knows them (the `diff` plugin's changes); live state, never history.
	public let git: WireTopicGit?
	/// The chat is a group's: who is in it, and how what was asked of them stands. No agent has
	/// this chat; it is drawn from its `log` alone.
	public let group_chat: WireTopicGroup?

	public init(id: String, title: String, state: WireTopicState, group: String?, master: Bool, manager: Bool, team_updates: Bool?, managers: [String]?, team_member: WireTopicMember?, read: String, created_ms: Int64, avatar: WireAvatar?, tools: [WireToolCall]?, subagents: [WireSubagent]?, pins: [WirePin]?, muted: Bool, kept: Bool, ephemeral: Bool, reload_pending: Bool, stale_ms: Int64?, limit_resets_ms: Int64?, background: WireTopicBackground?, running_jobs: UInt32?, turn_started_ms: Int64?, permission_mode: String?, headless: Bool?, choice_ms: Int64?, compacting_ms: Int64?, stopping_ms: Int64?, stale_build: WireStaleBuild?, deletion: WireTopicDeletion?, log: WireChatInLog?, shared_log: WireChatInLog?, lacks: WireTopicLacks?, ended: String?, deletes_ms: Int64?, sandbox: WireAgentSandbox?, worker: WireTopicWorker?, checkout: WireTopicCheckout?, declared: WireDeclared?, shared: WireSharedFrom?, shares: [WireShareTo]?, start: WireStart?, conversation: String?, fleet_key: String?, provider: String?, snoozed_until_ms: Int64?, settled: WireSettled?, git: WireTopicGit?, group_chat: WireTopicGroup?) {
		self.id = id
		self.title = title
		self.state = state
		self.group = group
		self.master = master
		self.manager = manager
		self.team_updates = team_updates
		self.managers = managers
		self.team_member = team_member
		self.read = read
		self.created_ms = created_ms
		self.avatar = avatar
		self.tools = tools
		self.subagents = subagents
		self.pins = pins
		self.muted = muted
		self.kept = kept
		self.ephemeral = ephemeral
		self.reload_pending = reload_pending
		self.stale_ms = stale_ms
		self.limit_resets_ms = limit_resets_ms
		self.background = background
		self.running_jobs = running_jobs
		self.turn_started_ms = turn_started_ms
		self.permission_mode = permission_mode
		self.headless = headless
		self.choice_ms = choice_ms
		self.compacting_ms = compacting_ms
		self.stopping_ms = stopping_ms
		self.stale_build = stale_build
		self.deletion = deletion
		self.log = log
		self.shared_log = shared_log
		self.lacks = lacks
		self.ended = ended
		self.deletes_ms = deletes_ms
		self.sandbox = sandbox
		self.worker = worker
		self.checkout = checkout
		self.declared = declared
		self.shared = shared
		self.shares = shares
		self.start = start
		self.conversation = conversation
		self.fleet_key = fleet_key
		self.provider = provider
		self.snoozed_until_ms = snoozed_until_ms
		self.settled = settled
		self.git = git
		self.group_chat = group_chat
	}
}

/// What a client asks for when the owner expands a tool line: the call whose
/// [`EDIT_MARK`] key it carries, read from the agent's transcript at that
/// moment. Answered by `tool_detail_result`; the worker keeps nothing of it.
public struct WireToolDetailRequest: Codable, Equatable, Sendable {
	public let request: String
	/// The chat the line is in; absent for the root chat.
	public let topic: String?
	/// The line's key: letters and digits, at most 32.
	public let key: String

	public init(request: String, topic: String?, key: String) {
		self.request = request
		self.topic = topic
		self.key = key
	}
}

/// How a [`ToolField`]'s value reads.
public enum WireFieldStyle: String, Codable, Equatable, Sendable {
	/// Words, in the text font; a long value is Markdown.
	case prose
	/// Code, a command or a path: monospaced, as written.
	case code
}

/// One argument of a tool call, or one part of an object or array argument.
public struct WireToolField: Codable, Equatable, Sendable {
	/// The argument's name, or an array item's number from 1; empty for an input that is one string.
	public let label: String
	/// Its value, with real line breaks and quotes. Empty for an object or array, whose
	/// parts follow it one level deeper.
	public let text: String
	public let style: WireFieldStyle
	/// It fits beside its label.
	public let short: Bool?
	/// How many objects and arrays it is inside.
	public let depth: UInt32?

	public init(label: String, text: String, style: WireFieldStyle, short: Bool?, depth: UInt32?) {
		self.label = label
		self.text = text
		self.style = style
		self.short = short
		self.depth = depth
	}
}

/// Where a tool call stands.
public enum WireToolStatus: String, Codable, Equatable, Sendable {
	/// Made, its result not yet written.
	case running
	case ok
	/// Its result says it failed.
	case failed
}

/// One tool call in full, bounded.
public struct WireToolDetail: Codable, Equatable, Sendable {
	public let key: String
	/// The tool's own name, as its line shows it.
	public let name: String
	public let status: WireToolStatus
	/// What it was given, as fields, short ones before long ones at each depth. At most
	/// [`DETAIL_INPUT_FIELDS`] and [`DETAIL_INPUT_BYTES`], from the first field on.
	public let input: [WireToolField]
	/// `input` stops short of the whole.
	public let input_truncated: Bool?
	/// What it returned, as text: the last [`DETAIL_OUTPUT_LINES`] lines and
	/// [`DETAIL_OUTPUT_BYTES`] bytes. Absent while it runs, and when its
	/// harness does not record results.
	public let output: String?
	/// `output` starts after the output's start.
	public let output_truncated: Bool?

	public init(key: String, name: String, status: WireToolStatus, input: [WireToolField], input_truncated: Bool?, output: String?, output_truncated: Bool?) {
		self.key = key
		self.name = name
		self.status = status
		self.input = input
		self.input_truncated = input_truncated
		self.output = output
		self.output_truncated = output_truncated
	}
}

/// The reply to `tool_detail`, to that connection alone and without `seq`.
/// `detail` is absent when the call can no longer be read: its transcript is
/// gone, its harness has none, or it is older than the worker reads.
public struct WireToolDetailResult: Codable, Equatable, Sendable {
	public let request: String
	public let topic: String?
	public let key: String
	public let detail: WireToolDetail?

	public init(request: String, topic: String?, key: String, detail: WireToolDetail?) {
		self.request = request
		self.topic = topic
		self.key = key
		self.detail = detail
	}
}

/// What a background job is.
public enum WireAgentJobKind: String, Codable, Equatable, Sendable {
	/// A shell command.
	case command
	/// A command that listens, such as a dev server: the agent does not wait for it.
	case server
	/// A command whose every line wakes the agent.
	case watcher
	/// Another agent it started: `subagents` tells more of it.
	case subagent
	/// Any other, such as a workflow.
	case task
}

/// One job an agent runs in the background now.
public struct WireAgentJob: Codable, Equatable, Sendable {
	/// Its harness's id, stable while it runs.
	public let id: String
	public let kind: WireAgentJobKind
	/// What it is, on one line: its description, else its command.
	public let title: String?
	public let started_ms: Int64?

	public init(id: String, kind: WireAgentJobKind, title: String?, started_ms: Int64?) {
		self.id = id
		self.kind = kind
		self.title = title
		self.started_ms = started_ms
	}
}

/// One background job in full, bounded. Its text is the job's own, with no
/// terminal escapes: plain text, never markdown.
public struct WireJobDetail: Codable, Equatable, Sendable {
	public let id: String
	/// Its command: the first [`JOB_TEXT_BYTES`]. Absent when it has none.
	public let command: String?
	/// `command` stops short of the whole.
	public let command_truncated: Bool?
	/// What it printed so far: the last [`JOB_OUTPUT_LINES`] lines and
	/// [`JOB_TEXT_BYTES`], empty before it prints. Absent when it can't be read.
	public let output: String?
	/// `output` starts after the output's start.
	public let output_truncated: Bool?
	/// It was seen to end: its harness's records say so, or its process is gone.
	public let ended: Bool?

	public init(id: String, command: String?, command_truncated: Bool?, output: String?, output_truncated: Bool?, ended: Bool?) {
		self.id = id
		self.command = command
		self.command_truncated = command_truncated
		self.output = output
		self.output_truncated = output_truncated
		self.ended = ended
	}
}

/// The background jobs an agent has now, servers among them.
public struct WireAgentJobs: Codable, Equatable, Sendable {
	public let jobs: [WireAgentJob]
	/// Its harness, or its computer's worker, doesn't say what they are:
	/// `jobs` has at most their kinds.
	public let untold: Bool?
	/// The job asked for, also when it is not one of `jobs`: it ended if it says
	/// so, else whether it still runs can't be told.
	public let open: WireJobDetail?

	public init(jobs: [WireAgentJob], untold: Bool?, open: WireJobDetail?) {
		self.jobs = jobs
		self.untold = untold
		self.open = open
	}
}

/// What a client asks for while it shows an agent's background jobs: all of
/// them, and `job` in full. Read at that moment; the worker keeps nothing of it.
public struct WireAgentJobsRequest: Codable, Equatable, Sendable {
	public let request: String
	/// The agent's chat; absent for the root chat.
	public let topic: String?
	/// The `id` of one of the jobs, at most 128 bytes.
	public let job: String?

	public init(request: String, topic: String?, job: String?) {
		self.request = request
		self.topic = topic
		self.job = job
	}
}

/// The reply to `agent_jobs`, to that connection alone and without `seq`.
public struct WireAgentJobsResult: Codable, Equatable, Sendable {
	public let request: String
	public let topic: String?
	public let jobs: WireAgentJobs

	public init(request: String, topic: String?, jobs: WireAgentJobs) {
		self.request = request
		self.topic = topic
		self.jobs = jobs
	}
}

/// What a [`Part`] is.
public enum WirePartKind: String, Codable, Equatable, Sendable {
	/// Markdown text.
	case text
	/// A tool call: its line and, when its harness keys its calls, its key.
	case tool
	/// A code change drawn as a card.
	case edit
	/// Consecutive tool calls folded into one line: `run`.
	case run
	/// What the agent thought, in a run's `parts`: its markdown.
	case thinking
}

/// What a run's work was, as its line counts it.
public enum WireWorkKind: String, Codable, Equatable, Sendable {
	/// Files read and searches.
	case read
	case edit
	/// Commands.
	case run
	case web
	/// Other agents it started.
	case agent
	case other
	/// Thoughts.
	case think
}

/// How much of one kind of work a run holds.
public struct WireWorkCount: Codable, Equatable, Sendable {
	public let kind: WireWorkKind
	public let count: UInt32

	public init(kind: WireWorkKind, count: UInt32) {
		self.kind = kind
		self.count = count
	}
}

/// Tool calls and thoughts between two pieces of agent text, folded into one line.
public struct WireToolRun: Codable, Equatable, Sendable {
	/// How the line starts: `Worked 9m`, `Working` while its calls go on, `Thought` without any.
	public let label: String
	/// The whole line read aloud: `Worked 9m, 6 reads, 3 edits, 5 commands, 14 lines added, 2 removed`.
	public let spoken: String
	/// What it did, in the order a line shows it: only the kinds it has.
	public let work: [WireWorkCount]
	/// How long it took, in seconds, when the chat's times tell.
	public let seconds: UInt32?
	/// Lines the run's live edits added and removed; zero without any.
	public let added: UInt32
	public let removed: UInt32
	/// The run is the running turn's newest and its calls go on.
	public let working: Bool?
	/// The `Tool` and `Thinking` parts it folds, in order; its edit cards follow it as parts of their own.
	public let parts: [WirePart]

	public init(label: String, spoken: String, work: [WireWorkCount], seconds: UInt32?, added: UInt32, removed: UInt32, working: Bool?, parts: [WirePart]) {
		self.label = label
		self.spoken = spoken
		self.work = work
		self.seconds = seconds
		self.added = added
		self.removed = removed
		self.working = working
		self.parts = parts
	}
}

/// One piece of a shown response, in the order the agent made them. The kit
/// builds them (`Message::parts`); a client draws them one after another.
public struct WirePart: Codable, Equatable, Sendable {
	public let kind: WirePartKind
	/// `Text`: the markdown. `Tool`: its line, `⏺ Bash(cargo test)`. Empty for `Edit`.
	public let text: String
	/// `Tool` and `Edit`: the call's key; a `Tool` with none cannot be expanded.
	public let key: String?
	/// `Edit`: the change.
	public let edit: WireLiveEdit?
	/// `Run`: the calls it folds.
	public let run: WireToolRun?

	public init(kind: WirePartKind, text: String, key: String?, edit: WireLiveEdit?, run: WireToolRun?) {
		self.kind = kind
		self.text = text
		self.key = key
		self.edit = edit
		self.run = run
	}
}

public struct WireQueueItem: Codable, Equatable, Sendable {
	public let id: String
	public let text: String
	/// It was on its way when its computer stopped, and may have arrived: `again` sends it again.
	public let unconfirmed: Bool?

	public init(id: String, text: String, unconfirmed: Bool?) {
		self.id = id
		self.text = text
		self.unconfirmed = unconfirmed
	}
}

/// An agent chat's messages waiting for the end of the agent's turn.
public struct WireQueue: Codable, Equatable, Sendable {
	public let topic: String
	public let items: [WireQueueItem]
	/// The item being handed to the agent now; not one of `items`.
	public let sending: String?
	/// A Stop, a refused message or one that may have arrived stopped it until the owner resumes it.
	public let paused: Bool

	public init(topic: String, items: [WireQueueItem], sending: String?, paused: Bool) {
		self.topic = topic
		self.items = items
		self.sending = sending
		self.paused = paused
	}
}

/// What the server offers this device.
public struct WireFeatures: Codable, Equatable, Sendable {
	public let personal_hub: Bool
	/// Replies can be read aloud.
	public let narration: Bool
	/// When the computer running narration is off: e.g. `"Voice runs on NAME, which is off"`.
	public let narration_away: String?
	/// Replies are rewritten for listening, so clients send them whole.
	public let narration_rewrite: Bool
	/// Voice can be transcribed, which spoken marks need.
	public let transcription: Bool?
	/// When the computer running transcription is off.
	public let transcription_away: String?
	/// The most voice one send carries, in seconds: one note, or all of a
	/// marked send's clips together. Clients stop recording there and send.
	public let voice_max_seconds: UInt32
	/// The VAPID public key (base64url) a browser subscribes to Web Push
	/// with; absent while Web Push is off.
	public let web_push_key: String?
	/// This device's person is the admin.
	public let admin: Bool?
	/// The server takes the `live` frame and shows Live Activities through
	/// APNs (`[plugins.app.apns]` set).
	public let live_activities: Bool?
	/// A voice call can start: `[plugins.app.voice]` names a provider and a
	/// brain. Only the admin's devices get it.
	public let voice_conversation: Bool?
	/// The worker still runs a binary an install has since replaced: clients
	/// show a banner asking the owner to restart it. The admin's devices only.
	public let worker_outdated: Bool?
	/// The hello asked for `deflate: "stream"` and gets it: every frame after
	/// this one is binary, continuing one raw deflate stream (RFC 1951), each
	/// ending at a sync flush with its last four bytes (`00 00 ff ff`) left off.
	public let deflate_stream: Bool?
	/// The server judges a `send` that comes again by its `ago_ms`.
	public let send_age: Bool?
	/// The server takes the `live_text` frame.
	public let live_text: Bool?
	/// `agents` `restart` takes `headless` (`true` without a terminal, `false` in one).
	public let restart_headless: Bool?
	/// `agents` `restart` takes `login`.
	public let restart_login: Bool?
	/// Group chats can be made here: absent, an app shows nothing of them.
	public let groups: Bool?

	public init(personal_hub: Bool, narration: Bool, narration_away: String?, narration_rewrite: Bool, transcription: Bool?, transcription_away: String?, voice_max_seconds: UInt32, web_push_key: String?, admin: Bool?, live_activities: Bool?, voice_conversation: Bool?, worker_outdated: Bool?, deflate_stream: Bool?, send_age: Bool?, live_text: Bool?, restart_headless: Bool?, restart_login: Bool?, groups: Bool?) {
		self.personal_hub = personal_hub
		self.narration = narration
		self.narration_away = narration_away
		self.narration_rewrite = narration_rewrite
		self.transcription = transcription
		self.transcription_away = transcription_away
		self.voice_max_seconds = voice_max_seconds
		self.web_push_key = web_push_key
		self.admin = admin
		self.live_activities = live_activities
		self.voice_conversation = voice_conversation
		self.worker_outdated = worker_outdated
		self.deflate_stream = deflate_stream
		self.send_age = send_age
		self.live_text = live_text
		self.restart_headless = restart_headless
		self.restart_login = restart_login
		self.groups = groups
	}
}

/// `voice_start`: opens a voice call; one at a time per owner.
public struct WireVoiceCallStart: Codable, Equatable, Sendable {
	public let request: String
	/// The agent's chat; absent for the Master.
	public let topic: String?
	/// The transport kinds the client implements, most preferred first.
	public let transports: [String]

	public init(request: String, topic: String?, transports: [String]) {
		self.request = request
		self.topic = topic
		self.transports = transports
	}
}

/// The reply to `voice_start`.
public struct WireVoiceCallStarted: Codable, Equatable, Sendable {
	public let request: String
	public let ok: Bool
	public let session: String?
	/// `kind`, one of the client's `transports`, and that kind's fields.
	public let transport: [String: JSON]?
	/// When an unused transport stops working.
	public let expires_ms: Int64?
	public let message: String?

	public init(request: String, ok: Bool, session: String?, transport: [String: JSON]?, expires_ms: Int64?, message: String?) {
		self.request = request
		self.ok = ok
		self.session = session
		self.transport = transport
		self.expires_ms = expires_ms
		self.message = message
	}
}

/// Where a voice call is.
public enum WireVoiceCallPhase: String, Codable, Equatable, Sendable {
	/// Waiting for the voice provider's side to connect.
	case connecting
	case live
	/// A turn is open and unanswered.
	case thinking
	case ended
}

/// Why a voice call ended.
public enum WireVoiceCallEnd: String, Codable, Equatable, Sendable {
	/// `voice_stop`.
	case stopped
	/// The call reached its longest.
	case limit
	/// The device's connection dropped, or the provider's side never connected.
	case connection
	/// The voice provider ended it or went away.
	case provider
	/// The brain ended it or went away.
	case brain
	/// It could not start.
	case refused
	/// A newer `voice_start` from the owner.
	case replaced
	/// The brain hung up when asked to.
	case hangup
}

/// The `voice` event: a call's phase, focus, or focused agent changed.
public struct WireVoiceCall: Codable, Equatable, Sendable {
	public let session: String
	public let phase: WireVoiceCallPhase
	/// The focused agent's chat; absent for the Master.
	public let topic: String?
	/// That agent's state, as in `topics`.
	public let agent: WireTopicState?
	/// Set when `phase` is `ended`.
	public let reason: WireVoiceCallEnd?

	public init(session: String, phase: WireVoiceCallPhase, topic: String?, agent: WireTopicState?, reason: WireVoiceCallEnd?) {
		self.session = session
		self.phase = phase
		self.topic = topic
		self.agent = agent
		self.reason = reason
	}
}

/// `voice_focus`: talk about another agent, or the Master when `topic` is absent.
public struct WireVoiceCallFocus: Codable, Equatable, Sendable {
	public let session: String
	public let topic: String?

	public init(session: String, topic: String?) {
		self.session = session
		self.topic = topic
	}
}

/// `voice_provider`, both ways: an event between the voice provider and the
/// client's transport module, as its transport kind defines it; at most 4 KiB.
public struct WireVoiceCallProvider: Codable, Equatable, Sendable {
	public let session: String
	public let event: [String: JSON]

	public init(session: String, event: [String: JSON]) {
		self.session = session
		self.event = event
	}
}

/// `voice_stop`: ends the call.
public struct WireVoiceCallStop: Codable, Equatable, Sendable {
	public let session: String

	public init(session: String) {
		self.session = session
	}
}

/// A harness's logo: blob IDs `fetch` returns, each named by its content, so
/// a client caches by ID. The SVG for browsers, a 96×96 PNG of it for the
/// rest; the dark variants for dark backgrounds, when the brand has them.
public struct WireHarnessLogo: Codable, Equatable, Sendable {
	public let svg: String
	public let png: String
	public let svg_dark: String?
	public let png_dark: String?

	public init(svg: String, png: String, svg_dark: String?, png_dark: String?) {
		self.svg = svg
		self.png = png
		self.svg_dark = svg_dark
		self.png_dark = png_dark
	}
}

/// An agent harness as the apps show it. An id no
/// harness has shows as itself with the generic agent icon.
public struct WireHarness: Codable, Equatable, Sendable {
	public let id: String
	/// The one label every surface shows.
	public let name: String
	/// Absent when it has none: the generic agent icon.
	public let logo: WireHarnessLogo?
	/// What it can do (docs/protocol.md, "Harnesses"); clients ignore ones
	/// they do not know.
	public let capabilities: [String]
	/// The efforts a launch takes, lowest first; empty for none.
	public let efforts: [String]
	/// New agents can run it.
	public let launchable: Bool
	/// Its harness is up.
	public let running: Bool

	public init(id: String, name: String, logo: WireHarnessLogo?, capabilities: [String], efforts: [String], launchable: Bool, running: Bool) {
		self.id = id
		self.name = name
		self.logo = logo
		self.capabilities = capabilities
		self.efforts = efforts
		self.launchable = launchable
		self.running = running
	}
}

/// The `harnesses` event: the whole list, replacing the last.
public struct WireHarnesses: Codable, Equatable, Sendable {
	public let harnesses: [WireHarness]

	public init(harnesses: [WireHarness]) {
		self.harnesses = harnesses
	}
}

/// What a list says of a chat with a `log`, which an app may never have opened: in the snapshot's
/// `lines` and the `chat_line` event, whole each time. What is live is not in it, as an app has
/// that of every chat: it says a running turn's newest words and an open card in place of `preview`.
public struct WireChatLine: Codable, Equatable, Sendable {
	public let topic: String
	/// The newest message outside a folded routine run, or at all in a chat of those alone, in one
	/// line; absent while there is none.
	public let preview: String?
	/// When that was said, else when the chat was made.
	public let active_ms: Int64
	/// Messages past what was read that count, in a muted chat only what sounds despite that. All
	/// of them, live ones too: an app adds none.
	public let unread: UInt32
	/// Rows are read up to this place of `log_chat`; `Topic::read` still marks what is no row.
	public let read_n: UInt64
	/// The place of the chat's newest row in `log_chat`, 0 while it has none: what "Mark as read"
	/// from a list sends as `n`, also for a chat never opened on the device.
	public let newest_n: UInt64
	/// The chat in the log all this is of, its `LogChat::id`.
	public let log_chat: String

	public init(topic: String, preview: String?, active_ms: Int64, unread: UInt32, read_n: UInt64, newest_n: UInt64, log_chat: String) {
		self.topic = topic
		self.preview = preview
		self.active_ms = active_ms
		self.unread = unread
		self.read_n = read_n
		self.newest_n = newest_n
		self.log_chat = log_chat
	}
}

/// Whether the coordinator hears a worker, as its registry says.
public enum WireWorkerState: String, Codable, Equatable, Sendable {
	case linked
	/// Its chats take no input until it links again.
	case unreachable
}

/// A worker of the coordinator, and where its app endpoint answers.
public struct WireWorkerAddress: Codable, Equatable, Sendable {
	public let id: String
	public let name: String
	/// Its OS, as `std::env::consts::OS` names it (`linux`, `macos`).
	public let os: String?
	/// The owner's pick: a built-in icon's name or one emoji
	/// (`vendetta_protocol::worker_icon`); absent, the default for `os`.
	public let icon: String?
	/// Set for a run's worker: its kind, whose name and mark its chats carry.
	public let run: WireRunKind?
	/// Its `wss://…/v1`, on the coordinator's app only; absent for a worker
	/// with no app endpoint, which no app can choose.
	public let url: String?
	/// Whether the coordinator hears it now.
	public let state: WireWorkerState
	/// `unreachable` because its Vendetta is older than the coordinator's:
	/// linked, and to be updated first.
	public let needs_update: Bool?
	/// No chat starts there nor moves there: the coordinator's own computer, unless its
	/// config lets agents run there.
	public let no_agents: Bool?

	public init(id: String, name: String, os: String?, icon: String?, run: WireRunKind?, url: String?, state: WireWorkerState, needs_update: Bool?, no_agents: Bool?) {
		self.id = id
		self.name = name
		self.os = os
		self.icon = icon
		self.run = run
		self.url = url
		self.state = state
		self.needs_update = needs_update
		self.no_agents = no_agents
	}
}

/// The groups a project's agents, and each team's members, are listed in,
/// top to bottom (docs/protocol.md, List order); a chat is in the first that matches.
public enum WireListBand: String, Codable, Equatable, Sendable {
	/// In the owner's pins.
	case pinned
	/// A project file declares it.
	case declared
	/// Any other not exited.
	case live
	case exited
}

/// One row of a section: a chat, and where it sits.
public struct WireListRow: Codable, Equatable, Sendable {
	/// The chat's topic ID. A chat with several managers has a row beneath each.
	public let topic: String
	/// How many managers above it the row is listed beneath, 0 to 8; its
	/// manager is the nearest row above it one level up.
	public let depth: UInt32
	/// The group it sorts in among its siblings; a reorder moves it only within it.
	public let band: WireListBand
	/// On a top-level row of a member none of whose managers share its
	/// project: its oldest manager's chat, which the row reads "Managed by".
	public let managed_by: String?
	/// On a nested row whose chat's project differs from its manager's: the
	/// row shows the chat's project.
	public let elsewhere: Bool?

	public init(topic: String, depth: UInt32, band: WireListBand, managed_by: String?, elsewhere: Bool?) {
		self.topic = topic
		self.depth = depth
		self.band = band
		self.managed_by = managed_by
		self.elsewhere = elsewhere
	}
}

/// One project's chats in the list.
public struct WireListSection: Codable, Equatable, Sendable {
	/// The group's ID; `ungrouped` for chats in none.
	public let id: String
	/// The group's name; `Other` for chats in none.
	public let title: String
	/// Its rows in display order, each manager followed by its team at any depth.
	public let rows: [WireListRow]

	public init(id: String, title: String, rows: [WireListRow]) {
		self.id = id
		self.title = title
		self.rows = rows
	}
}

/// The `list` event: every chat in the order every client shows it
/// (docs/app-protocol.md, Chat list), whole, replacing the last. The server
/// computes it; clients never sort it.
public struct WireChatList: Codable, Equatable, Sendable {
	/// The Master's chat, above every section; absent when there is none.
	public let master: String?
	/// The projects in order: Chats, pinned projects in pin order, then the rest.
	public let sections: [WireListSection]?

	public init(master: String?, sections: [WireListSection]?) {
		self.master = master
		self.sections = sections
	}
}

/// The `pinned` event: the owner's pins, both lists whole, replacing the last.
public struct WirePinned: Codable, Equatable, Sendable {
	/// Pinned agents' chats, as topic IDs, in the order pinned.
	public let agents: [String]?
	/// Pinned projects by title (`NAME · SHARER` for a shared one), in pin order.
	public let projects: [String]?

	public init(agents: [String]?, projects: [String]?) {
		self.agents = agents
		self.projects = projects
	}
}

/// The full state, sent when a device cannot resume from its cursor.
public struct WireSnapshot: Codable, Equatable, Sendable {
	public let epoch: String
	public let seq: UInt64
	public let device: String
	public let features: WireFeatures
	/// Every harness, in the server's order.
	public let harnesses: [WireHarness]?
	public let groups: [WireGroup]
	public let topics: [WireTopic]
	public let messages: [WireMessage]
	public let root_read: String
	public let queues: [WireQueue]
	/// The Progress of each chat that has one.
	public let progress: [WireAgentProgress]?
	/// What the list says of each chat with a `log`.
	public let lines: [WireChatLine]?
	/// The chats whose older messages the server holds past the snapshot's
	/// [`SNAPSHOT_MESSAGES`], by topic, `""` for the root chat: an `older`
	/// request reads them.
	public let older: [String]?
	/// Every owner message that waits for its agent, also one past the
	/// snapshot's messages or from before a restart. One a client holds as
	/// waiting that is not here waits no longer. Always sent: without it a
	/// client knows only of the messages the snapshot carries.
	public let waiting: [WireMessageReceipt]?
	/// Every worker of this server's coordinator, which the owner can choose
	/// in a client to connect to instead, with the same token.
	/// Empty from a worker with no coordinator.
	public let workers: [WireWorkerAddress]?
	/// The id of the worker this endpoint is, while it has a coordinator:
	/// a client paired with it reads another worker's chats read-only while
	/// the coordinator does not hear that worker. Absent on the coordinator's app and on a
	/// worker with no coordinator.
	public let self_worker: String?
	/// This server's own address, `https://HOST/`, which its links name: a client
	/// may reach it at another.
	public let web_base: String?
	/// The web app's address at that worker's coordinator, where the other
	/// workers' chats are; absent where the coordinator names none.
	public let coordinator_web: String?
	/// The chat list in the order every client shows it (`list` event).
	public let list: WireChatList?
	/// The owner's pins (`pinned` event).
	public let pinned: WirePinned?

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures, harnesses: [WireHarness]?, groups: [WireGroup], topics: [WireTopic], messages: [WireMessage], root_read: String, queues: [WireQueue], progress: [WireAgentProgress]?, lines: [WireChatLine]?, older: [String]?, waiting: [WireMessageReceipt]?, workers: [WireWorkerAddress]?, self_worker: String?, web_base: String?, coordinator_web: String?, list: WireChatList?, pinned: WirePinned?) {
		self.epoch = epoch
		self.seq = seq
		self.device = device
		self.features = features
		self.harnesses = harnesses
		self.groups = groups
		self.topics = topics
		self.messages = messages
		self.root_read = root_read
		self.queues = queues
		self.progress = progress
		self.lines = lines
		self.older = older
		self.waiting = waiting
		self.workers = workers
		self.self_worker = self_worker
		self.web_base = web_base
		self.coordinator_web = coordinator_web
		self.list = list
		self.pinned = pinned
	}
}

/// A client's request for a chat's messages before one it holds, as when
/// the owner scrolls up past them or a snapshot left a gap.
public struct WireOlder: Codable, Equatable, Sendable {
	public let request: String
	/// Absent for the root chat.
	public let topic: String?
	/// A message ID: messages ordered before it are read, whether or not the
	/// server still holds it. Empty: the chat's newest.
	public let before: String
	/// At most [`MAX_OLDER`]; 50 when absent.
	public let limit: UInt32?

	public init(request: String, topic: String?, before: String, limit: UInt32?) {
		self.request = request
		self.topic = topic
		self.before = before
		self.limit = limit
	}
}

/// The reply to `older`, to that connection alone and without `seq`: up to
/// `limit` messages before `before`, oldest first, and whether the server
/// holds older ones still.
public struct WireOlderResult: Codable, Equatable, Sendable {
	public let request: String
	/// Absent for the root chat.
	public let topic: String?
	public let before: String
	public let messages: [WireMessage]
	public let more: Bool

	public init(request: String, topic: String?, before: String, messages: [WireMessage], more: Bool) {
		self.request = request
		self.topic = topic
		self.before = before
		self.messages = messages
		self.more = more
	}
}

/// A resumed connection; missed events follow.
public struct WireWelcome: Codable, Equatable, Sendable {
	public let epoch: String
	public let seq: UInt64
	public let device: String
	public let features: WireFeatures
	public let harnesses: [WireHarness]?
	/// As the snapshot's.
	public let workers: [WireWorkerAddress]?
	/// As the snapshot's.
	public let self_worker: String?
	/// As the snapshot's.
	public let web_base: String?
	/// As the snapshot's.
	public let coordinator_web: String?
	/// The chat list now, as the snapshot's; the missed events follow it.
	public let list: WireChatList?

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures, harnesses: [WireHarness]?, workers: [WireWorkerAddress]?, self_worker: String?, web_base: String?, coordinator_web: String?, list: WireChatList?) {
		self.epoch = epoch
		self.seq = seq
		self.device = device
		self.features = features
		self.harnesses = harnesses
		self.workers = workers
		self.self_worker = self_worker
		self.web_base = web_base
		self.coordinator_web = coordinator_web
		self.list = list
	}
}

/// What a conversation link opens: what `agents` `conversation` answers.
public struct WireLinkedChat: Codable, Equatable, Sendable {
	/// The app chat of the conversation the link names.
	public let topic: String?
	/// The conversation in the message log, also where no app chat has it. The reply a link names
	/// is the row whose message has its `anchor`.
	public let log: WireChatInLog?
	/// Without either, why, in words to show.
	public let reason: String?

	public init(topic: String?, log: WireChatInLog?, reason: String?) {
		self.topic = topic
		self.log = log
		self.reason = reason
	}
}

/// A conversation from Vendetta's activity history.
public struct WireHistoryEntry: Codable, Equatable, Sendable {
	/// A handle valid until the server lists history again.
	public let id: String
	public let title: String
	public let provider: String
	public let project: String
	public let state: WireTopicState
	public let updated_ms: Int64
	/// The app chat of this conversation, when it has one.
	public let topic: String?
	/// Vendetta's identity for the conversation as this endpoint sees it.
	public let conversation_key: String
	/// The agent is muted, by the owner or its manager: History lists it
	/// below the rest, and searches rank it after them.
	public let muted: Bool
	/// The owner keeps the conversation: auto-delete never removes it.
	public let kept: Bool
	/// It goes once idle for the server's `ephemeral_after_ms`; its
	/// `deletes_ms`, live or stopped, is when, while it stays idle.
	public let ephemeral: Bool
	/// When auto-delete will remove this stopped conversation.
	public let deletes_ms: Int64?
	/// The project sandbox the agent runs in; absent for the host's own.
	public let sandbox: WireAgentSandbox?
	/// The project file that declares the agent.
	public let declared: WireDeclared?
	/// Another person shares this conversation.
	public let shared: WireSharedFrom?
	/// Its picture, as its chat's `avatar` would be: the owner's for its
	/// chat, else the one drawn for the conversation (`generated`).
	public let avatar: WireAvatar?

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, updated_ms: Int64, topic: String?, conversation_key: String, muted: Bool, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, sandbox: WireAgentSandbox?, declared: WireDeclared?, shared: WireSharedFrom?, avatar: WireAvatar?) {
		self.id = id
		self.title = title
		self.provider = provider
		self.project = project
		self.state = state
		self.updated_ms = updated_ms
		self.topic = topic
		self.conversation_key = conversation_key
		self.muted = muted
		self.kept = kept
		self.ephemeral = ephemeral
		self.deletes_ms = deletes_ms
		self.sandbox = sandbox
		self.declared = declared
		self.shared = shared
		self.avatar = avatar
	}
}

/// What a place is (docs/protocol.md, "Projects").
public enum WirePlaceKind: String, Codable, Equatable, Sendable {
	/// This host, or another worker of the coordinator's.
	case host
	/// A project sandbox: a container that runs only its own project.
	case sandbox
	/// A new run, made first: its kind, in `ProjectChoices::runs`, is the
	/// place's last part.
	case run
}

/// Why a project's agent cannot start on a place (docs/protocol.md, "Projects").
public enum WireProjectRefusal: String, Codable, Equatable, Sendable {
	/// No project has that id.
	case projectUnknown = "project_unknown"
	/// No place has that name.
	case placeUnknown = "place_unknown"
	/// No checkout there and none can be cloned: the repository has no
	/// remote, or the person's sandbox gets no git.
	case projectNoCheckout = "project_no_checkout"
	/// Its remote does not answer from there.
	case projectUnreachable = "project_unreachable"
	/// The place is another worker that does not answer now: not linked to
	/// the coordinator, or its answer failed.
	case workerUnreachable = "worker_unreachable"
}

/// A place a new agent could start on: `host`, this host, or a project
/// sandbox's name. It starts in its `checkout`, or with none, in a clone
/// when `clonable`; else it is refused, as `refused` and `reason` say.
/// A `run` place makes a new run named after the project, and with `-NAME`
/// added to it, the run of that name.
public struct WireProjectPlace: Codable, Equatable, Sendable {
	public let place: String
	/// A host (`host`: this one or another worker; also when absent) or
	/// a project's sandbox; pickers list hosts first.
	public let kind: WirePlaceKind?
	/// A sandbox's host, or the worker that makes a run, by its worker's
	/// name; none for this host.
	public let on: String?
	/// `linux` or `macos`; empty when the place did not say.
	public let os: String
	public let tags: [String]
	/// The project's checkout there.
	public let checkout: String?
	/// With no checkout, whether a start there clones one first.
	public let clonable: Bool
	public let refused: WireProjectRefusal?
	/// Why it cannot start there, for people.
	public let reason: String?

	public init(place: String, kind: WirePlaceKind?, on: String?, os: String, tags: [String], checkout: String?, clonable: Bool, refused: WireProjectRefusal?, reason: String?) {
		self.place = place
		self.kind = kind
		self.on = on
		self.os = os
		self.tags = tags
		self.checkout = checkout
		self.clonable = clonable
		self.refused = refused
		self.reason = reason
	}
}

/// One checkout or worktree of a project's repository on one place.
public struct WireProjectCheckout: Codable, Equatable, Sendable {
	public let place: String
	/// Its root, as the place sees it.
	public let path: String
	/// Its folder's name, as lists show it.
	public let name: String
	/// Its folder is gone; kept while history points at it.
	public let gone: Bool

	public init(place: String, path: String, name: String, gone: Bool) {
		self.place = place
		self.path = path
		self.name = name
		self.gone = gone
	}
}

/// A project a new agent can start in: a record, one repository wherever
/// its checkouts are. `create` takes its `id` as `project_id`, one of its
/// `places` as `place`, and `project_set` its `name`, `color`, and
/// `default_place`.
public struct WireProjectChoice: Codable, Equatable, Sendable {
	public let id: String
	/// Unique among the projects.
	public let name: String
	/// 0 to 11: hue `45 + 30 × color` degrees.
	public let color: UInt32
	/// Where a launch with no `place` runs: `host` unless the owner set it.
	public let default_place: String
	/// The owner set `default_place`: a picker starts on it, not on `auto`.
	/// `project_set` with the place `auto` ends that.
	public let pinned: Bool?
	/// The place `auto`, where a launch may name it: pickers list it first,
	/// and start on it unless `pinned`.
	public let auto: WireProjectPlace?
	/// The built-in Chats project: agents outside any repository.
	public let chats: Bool
	/// Its live agents.
	public let agents: UInt32
	/// Every place it could start on, `default_place` first.
	public let places: [WireProjectPlace]
	/// Its checkouts and worktrees, by which a project's chats are grouped.
	public let checkouts: [WireProjectCheckout]

	public init(id: String, name: String, color: UInt32, default_place: String, pinned: Bool?, auto: WireProjectPlace?, chats: Bool, agents: UInt32, places: [WireProjectPlace], checkouts: [WireProjectCheckout]) {
		self.id = id
		self.name = name
		self.color = color
		self.default_place = default_place
		self.pinned = pinned
		self.auto = auto
		self.chats = chats
		self.agents = agents
		self.places = places
		self.checkouts = checkouts
	}
}

/// `agents projects`' reply: every project, Chats among it, with the places
/// a new agent of each can start on.
public struct WireProjectChoices: Codable, Equatable, Sendable {
	public let projects: [WireProjectChoice]
	/// The kinds of run its places offer, by which clients word and draw them.
	public let runs: [WireRunKind]?

	public init(projects: [WireProjectChoice], runs: [WireRunKind]?) {
		self.projects = projects
		self.runs = runs
	}
}

/// A model and effort; `None` leaves the provider's own default.
public struct WireLaunchChoice: Codable, Equatable, Sendable {
	public let model: String?
	public let effort: String?

	public init(model: String?, effort: String?) {
		self.model = model
		self.effort = effort
	}
}

/// A model a provider's picker offers: `id`, what a launch or a change takes,
/// and `name`, how the provider shows it ("Opus 5.5"; Codex its id).
public struct WireLaunchModel: Codable, Equatable, Sendable {
	public let id: String
	public let name: String
	/// The login it runs on; the Login row's pick shows only its models.
	/// Absent: offered on every login.
	public let login: WireLoginProvider?
	/// Set when only that source of its login has it.
	public let source: WireLoginSource?
	/// The efforts it takes, lowest first, where they are not all its
	/// harness's; empty for none.
	public let efforts: [String]?

	public init(id: String, name: String, login: WireLoginProvider?, source: WireLoginSource?, efforts: [String]?) {
		self.id = id
		self.name = name
		self.login = login
		self.source = source
		self.efforts = efforts
	}
}

/// What a new agent of one provider can run with: suggested models (any
/// other may be typed), and what the agents a manager creates run with
/// unless it names its own. Its efforts, and whether a running agent of it
/// takes another model and effort (`changes_model_live`), are its [`Harness`]'s.
public struct WireLaunchProvider: Codable, Equatable, Sendable {
	public let provider: String
	public let models: [WireLaunchModel]
	public let team: WireLaunchChoice
	/// Every login a new agent of it can start on here: coordinator ones
	/// only while joined and served; a sandbox's, what its Sharing grants.
	public let logins: [WireLaunchLogin]?
	/// The login a start naming none takes, placement aside.
	public let default_login: WireAgentLogin?

	public init(provider: String, models: [WireLaunchModel], team: WireLaunchChoice, logins: [WireLaunchLogin]?, default_login: WireAgentLogin?) {
		self.provider = provider
		self.models = models
		self.team = team
		self.logins = logins
		self.default_login = default_login
	}
}

/// What an agent runs with when nobody picks a model or an effort. What its
/// harness doesn't say is absent.
public struct WireStartDefault: Codable, Equatable, Sendable {
	/// The project folder whose own settings make it differ; absent: anywhere else.
	public let folder: String?
	/// The login it starts on; absent: its harness's `default_login`.
	public let login: WireAgentLogin?
	/// The model, by its id in the harness's list when that has it.
	public let model: String?
	/// That model's name.
	public let name: String?
	/// The effort of a model `efforts` doesn't have.
	public let effort: String?
	/// The effort each model starts at, by its id.
	public let efforts: [String: String]?

	public init(folder: String?, login: WireAgentLogin?, model: String?, name: String?, effort: String?, efforts: [String: String]?) {
		self.folder = folder
		self.login = login
		self.model = model
		self.name = name
		self.effort = effort
		self.efforts = efforts
	}
}

/// `agents set_choice`: the model and effort a chat's running agent was
/// moved to, the part not changed absent. `queued` when it waits for the
/// running turn to end; `saved` when its restores run with them too;
/// `switching` when the agent has not finished, and may yet refuse or ask.
public struct WireAgentChoiceChange: Codable, Equatable, Sendable {
	public let model: String?
	public let effort: String?
	public let queued: Bool
	public let saved: Bool
	public let switching: Bool?

	public init(model: String?, effort: String?, queued: Bool, saved: Bool, switching: Bool?) {
		self.model = model
		self.effort = effort
		self.queued = queued
		self.saved = saved
		self.switching = switching
	}
}

/// `agents team_choices` and `set_team_choice`: what the agents a manager
/// creates run with, by provider, unless its create names its own; a part
/// left out is that provider's `team` in `options`.
public struct WireTeamChoices: Codable, Equatable, Sendable {
	public let choices: [String: WireLaunchChoice]

	public init(choices: [String: WireLaunchChoice]) {
		self.choices = choices
	}
}

/// `agents team_updates` and `set_team_updates`: whether a manager's replies to
/// team updates alert the owner as any reply does; the global setting for
/// `team_updates`, and the one `set_team_updates` set (a chat's effective one).
public struct WireTeamUpdates: Codable, Equatable, Sendable {
	public let on: Bool

	public init(on: Bool) {
		self.on = on
	}
}

/// What an owner's attachment is.
public enum WireUploadKind: String, Codable, Equatable, Sendable {
	case photo
	case voice
	case document
	/// A video, uploaded in pieces first and named by `upload`.
	case video
}

/// A photo, voice note, document, or video a request carries, as `agents
/// create` takes them; `send`'s are these with `marks`.
public struct WireUpload: Codable, Equatable, Sendable {
	public let kind: WireUploadKind
	public let mime: String
	/// The file, base64; absent for an uploaded one.
	public let data: String?
	/// A video's or large document's complete upload (`upload_start`).
	public let upload: String?
	public let file_name: String?
	/// A voice note's length in seconds, as the device measured it; the
	/// server measures it again.
	public let duration: UInt32?

	public init(kind: WireUploadKind, mime: String, data: String?, upload: String?, file_name: String?, duration: UInt32?) {
		self.kind = kind
		self.mime = mime
		self.data = data
		self.upload = upload
		self.file_name = file_name
		self.duration = duration
	}
}

/// Starts or resumes the upload of an owner's video or document.
public struct WireUploadStart: Codable, Equatable, Sendable {
	/// The client's ID for it, unique on the device.
	public let upload: String
	/// `video` or `document`.
	public let kind: WireUploadKind
	public let mime: String
	public let size: UInt32
	public let file_name: String?

	public init(upload: String, kind: WireUploadKind, mime: String, size: UInt32, file_name: String?) {
		self.upload = upload
		self.kind = kind
		self.mime = mime
		self.size = size
		self.file_name = file_name
	}
}

/// One piece of an upload, at the bytes the server holds so far.
public struct WireUploadChunk: Codable, Equatable, Sendable {
	public let upload: String
	public let offset: UInt32
	/// Base64, at most 4 MiB decoded.
	public let data: String

	public init(upload: String, offset: UInt32, data: String) {
		self.upload = upload
		self.offset = offset
		self.data = data
	}
}

/// Removes an upload.
public struct WireUploadCancel: Codable, Equatable, Sendable {
	public let upload: String

	public init(upload: String) {
		self.upload = upload
	}
}

/// Where an upload stands, the reply to `upload_start` and `upload_chunk`.
public struct WireUploadStatus: Codable, Equatable, Sendable {
	public let upload: String
	/// The bytes the server holds: the next chunk's offset.
	public let received: UInt32
	public let size: UInt32
	/// The piece size to send.
	public let chunk: UInt32
	/// Every byte arrived and the video was checked.
	public let complete: Bool?
	/// Why the server no longer holds it.
	public let message: String?

	public init(upload: String, received: UInt32, size: UInt32, chunk: UInt32, complete: Bool?, message: String?) {
		self.upload = upload
		self.received = received
		self.size = size
		self.chunk = chunk
		self.complete = complete
		self.message = message
	}
}

/// `agents create`'s reply, sent at once: the new agent's chat, which shows
/// its start (`Topic::start`) until the agent is ready.
public struct WireCreatedAgent: Codable, Equatable, Sendable {
	public let topic: String

	public init(topic: String) {
		self.topic = topic
	}
}

/// `agents retry`'s reply: the chat whose start runs again.
public struct WireRetriedStart: Codable, Equatable, Sendable {
	public let topic: String

	public init(topic: String) {
		self.topic = topic
	}
}

/// `agents options`: the provider preselected for a new agent, and each
/// launchable provider's choices.
public struct WireLaunchOptions: Codable, Equatable, Sendable {
	public let default_provider: String
	/// How long an ephemeral conversation stays idle before it goes.
	public let ephemeral_after_ms: Int64
	public let providers: [WireLaunchProvider]
	/// Per project, the providers whose team model and effort there differ
	/// from their `team`, as that project's workflows set them.
	public let project_teams: [String: [String: WireLaunchChoice]]?
	/// Per place (`host`, a sandbox, `WORKER`, `WORKER/SANDBOX`), per
	/// harness, what placement rules deny there: only places and harnesses
	/// with something denied.
	public let placement: [String: [String: WirePlacementVerdict]]?
	/// Per place (`host`, or another worker `WORKER`), per harness that can run
	/// headless there, whether headless is that computer's default (`true`) or
	/// regular is (`false`). Absent for a place or harness: headless is not
	/// offered there.
	public let headless: [String: [String: Bool]]?
	/// Per place, as `headless`, per harness, what an agent there runs with
	/// when nobody picks: for each login and project folder that makes it
	/// differ. Absent for a place or harness: not known (yet); an entry
	/// without a model: its harness doesn't say.
	public let defaults: [String: [String: [WireStartDefault]]]?

	public init(default_provider: String, ephemeral_after_ms: Int64, providers: [WireLaunchProvider], project_teams: [String: [String: WireLaunchChoice]]?, placement: [String: [String: WirePlacementVerdict]]?, headless: [String: [String: Bool]]?, defaults: [String: [String: [WireStartDefault]]]?) {
		self.default_provider = default_provider
		self.ephemeral_after_ms = ephemeral_after_ms
		self.providers = providers
		self.project_teams = project_teams
		self.placement = placement
		self.headless = headless
		self.defaults = defaults
	}
}

/// One message of an overview peek, as one plain paragraph.
public struct WireOverviewMessage: Codable, Equatable, Sendable {
	/// The owner's prompt, not the agent's text.
	public let owner: Bool
	/// The agent's text between steps, not a final reply.
	public let response: Bool
	public let text: String
	public let ts_ms: Int64

	public init(owner: Bool, response: Bool, text: String, ts_ms: Int64) {
		self.owner = owner
		self.response = response
		self.text = text
		self.ts_ms = ts_ms
	}
}

/// How far an agent is through its current turn's todo list.
public struct WireTodoProgress: Codable, Equatable, Sendable {
	public let done: UInt32
	public let total: UInt32

	public init(done: UInt32, total: UInt32) {
		self.done = done
		self.total = total
	}
}

public struct WireOverviewAgent: Codable, Equatable, Sendable {
	/// An ended conversation's history handle, which `resume` takes.
	public let id: String
	public let title: String
	public let provider: String
	public let project: String
	public let state: WireTopicState
	/// What it is doing or asks, when the provider says.
	public let detail: String
	public let updated_ms: Int64
	/// Its app chat, when it has one.
	public let topic: String?
	public let conversation_key: String
	/// The owner keeps the conversation: auto-delete never removes it.
	public let kept: Bool
	/// It goes once idle for the server's `ephemeral_after_ms`; its
	/// `deletes_ms`, live or stopped, is when, while it stays idle.
	public let ephemeral: Bool
	/// When auto-delete will remove this stopped conversation.
	public let deletes_ms: Int64?
	/// The project sandbox the agent runs in; absent for the host's own.
	public let sandbox: WireAgentSandbox?
	/// The project file that declares the agent.
	public let declared: WireDeclared?
	/// Another person shares this conversation.
	public let shared: WireSharedFrom?
	/// A live agent's newest prompts, replies, and in-between text, oldest
	/// first, when it has a transcript.
	public let peek: [WireOverviewMessage]?
	/// A live agent's todo list of its current or last turn, in its chat.
	public let todo: WireTodoProgress?
	/// The schedule that started this live agent.
	public let schedule: String?
	/// Muted chats are hidden in Overview unless "Show muted" is active.
	public let muted: Bool?
	/// When this agent last replied or finished a turn, when known.
	public let last_reply_ms: Int64?

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, detail: String, updated_ms: Int64, topic: String?, conversation_key: String, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, sandbox: WireAgentSandbox?, declared: WireDeclared?, shared: WireSharedFrom?, peek: [WireOverviewMessage]?, todo: WireTodoProgress?, schedule: String?, muted: Bool?, last_reply_ms: Int64?) {
		self.id = id
		self.title = title
		self.provider = provider
		self.project = project
		self.state = state
		self.detail = detail
		self.updated_ms = updated_ms
		self.topic = topic
		self.conversation_key = conversation_key
		self.kept = kept
		self.ephemeral = ephemeral
		self.deletes_ms = deletes_ms
		self.sandbox = sandbox
		self.declared = declared
		self.shared = shared
		self.peek = peek
		self.todo = todo
		self.schedule = schedule
		self.muted = muted
		self.last_reply_ms = last_reply_ms
	}
}

public struct WireOverviewTask: Codable, Equatable, Sendable {
	public let id: String
	public let title: String
	public let project: String?
	public let due_ms: Int64?
	public let all_day: Bool
	public let deadline: Bool
	public let overdue: Bool

	public init(id: String, title: String, project: String?, due_ms: Int64?, all_day: Bool, deadline: Bool, overdue: Bool) {
		self.id = id
		self.title = title
		self.project = project
		self.due_ms = due_ms
		self.all_day = all_day
		self.deadline = deadline
		self.overdue = overdue
	}
}

/// A project's own colour, as `canvas_color` set it or the server gave it.
public struct WireProjectColor: Codable, Equatable, Sendable {
	public let project: String
	/// Another person's shared project: their name, which `canvas_color` takes.
	public let person: String?
	/// 0 to 11: hue `45 + 30 × color` degrees.
	public let color: UInt32

	public init(project: String, person: String?, color: UInt32) {
		self.project = project
		self.person = person
		self.color = color
	}
}

/// Every project colour the server keeps, each live project's among them,
/// so lists colour projects with no live agent: what `project_colors` answers.
public struct WireProjectColors: Codable, Equatable, Sendable {
	public let colors: [WireProjectColor]

	public init(colors: [WireProjectColor]) {
		self.colors = colors
	}
}

/// An earlier epoch of a log, and its last change.
public struct WireLogEpoch: Codable, Equatable, Sendable {
	public let epoch: String
	public let until: UInt64

	public init(epoch: String, until: UInt64) {
		self.epoch = epoch
		self.until = until
	}
}

/// A place in one computer's log. An app gives it back as it got it.
public struct WireLogPlace: Codable, Equatable, Sendable {
	public let epoch: String
	public let rev: UInt64
	public let seen: UInt64
	public let before: [WireLogEpoch]?

	public init(epoch: String, rev: UInt64, seen: UInt64, before: [WireLogEpoch]?) {
		self.epoch = epoch
		self.rev = rev
		self.seen = seen
		self.before = before
	}
}

/// A computer whose chats can be read here: `computers`' answer lists them.
public struct WireLogComputer: Codable, Equatable, Sendable {
	/// Its worker's ID, empty for one with no coordinator; `person:NAME` for who shares chats.
	public let worker: String
	public let name: String?
	/// Where its log stands; absent while there is nothing of it yet.
	public let at: WireLogPlace?
	/// It can't be reached: its chats are as they were then.
	public let as_of: Int64?
	/// Its log can't be read now; the others can.
	public let failed: Bool?
	/// How many logs it lost are read here with it: with another number than before its chats are
	/// listed again.
	public let earlier: UInt32?

	public init(worker: String, name: String?, at: WireLogPlace?, as_of: Int64?, failed: Bool?, earlier: UInt32?) {
		self.worker = worker
		self.name = name
		self.at = at
		self.as_of = as_of
		self.failed = failed
		self.earlier = earlier
	}
}

/// `computers`' answer.
public struct WireLogComputers: Codable, Equatable, Sendable {
	public let computers: [WireLogComputer]
	/// Who shares chats could not be asked for: those not here may still.
	public let partly: Bool?

	public init(computers: [WireLogComputer], partly: Bool?) {
		self.computers = computers
		self.partly = partly
	}
}

/// A kept chat, whatever its age.
public struct WireLogChat: Codable, Equatable, Sendable {
	public let id: String
	public let harness: String
	/// Its conversation's name, the one its live chat has as `fleet_key`: the same after a log is
	/// lost and made anew, when `id` is another. Absent for a chat with no conversation.
	public let fleet_key: String?
	public let project: String?
	public let title: String?
	public let created: Int64
	/// Its newest row's place, and when that was said.
	public let n: UInt64
	public let ts: Int64
	/// Read up to this place.
	public let read_n: UInt64

	public init(id: String, harness: String, fleet_key: String?, project: String?, title: String?, created: Int64, n: UInt64, ts: Int64, read_n: UInt64) {
		self.id = id
		self.harness = harness
		self.fleet_key = fleet_key
		self.project = project
		self.title = title
		self.created = created
		self.n = n
		self.ts = ts
		self.read_n = read_n
	}
}

/// `chats`' answer: the last active first.
public struct WireLogChats: Codable, Equatable, Sendable {
	public let chats: [WireLogChat]
	/// There are more: ask again with `after`, the last one's `ts` and `id`.
	public let more: Bool?

	public init(chats: [WireLogChat], more: Bool?) {
		self.chats = chats
		self.more = more
	}
}

/// How a permission dialog ended. What the call was given is on the call's own row alone, which
/// `about` names. A subagent's call has no row in the chat: then `about` is absent, and the row's
/// `name` is the tool. A dialog nobody is known to have answered has no row.
public struct WireLogDecision: Codable, Equatable, Sendable {
	/// The call's key: its row's `source`, and the card's `call`. Absent where it is not known.
	public let call: String?
	public let allowed: Bool
	/// `owner`, here or in the agent's terminal, or `rule`, one the owner or the harness set, with
	/// nobody asked. Of any other, say only what was decided.
	public let by: String

	public init(call: String?, allowed: Bool, by: String) {
		self.call = call
		self.allowed = allowed
		self.by = by
	}
}

/// A stored picture or file, read with `file`.
public struct WireLogFile: Codable, Equatable, Sendable {
	public let hash: String
	public let size: UInt64
	public let mime: String

	public init(hash: String, size: UInt64, mime: String) {
		self.hash = hash
		self.size = size
		self.mime = mime
	}
}

/// One row of a chat, whole, as it is now.
public struct WireLogRow: Codable, Equatable, Sendable {
	public let chat: String
	/// Its name in the chat, which never changes.
	public let key: UInt64
	/// Its place, from 1 on without holes; absent while a message waits.
	public let n: UInt64?
	public let rev: UInt64
	/// What the harness's record of it is called, the same however often it is read: a tool call's
	/// key, as its line in a running turn has it and `tool_detail` takes it; of anything else, an
	/// ID only compared with a live message's `sources`. A message given to the agent has its own
	/// from the start, also while it waits. Absent on what neither says.
	public let source: String?
	/// `message`, `reply`, `thinking`, `tool`, `question`, `approval` (a plan), `answer`, `file`,
	/// `decision`, `notice` or `place`.
	public let kind: String
	/// Of a message: `waiting`, `given`, `read`, `cancelled`, `refused` or `may_have_arrived`.
	public let state: String?
	public let why: String?
	/// The key of the row it replies to or answers, or whose call it decides.
	public let about: UInt64?
	/// What a message was sent under: the `client_id` of one an app sent and that was saved before its
	/// agent got it, else an ID of the log's own.
	public let request: String?
	public let ts: Int64
	/// What it said was deleted.
	public let erased: Bool?
	/// What to draw, its ID `CHAT.KEY`; absent for a row that draws no message.
	public let message: WireMessage?
	/// The tool's name, or what a notice says.
	public let name: String?
	/// A tool call's whole line, `⏺ Bash(cargo test)`, as a running turn shows it but without its
	/// key, which is the row's `source`. Absent where only the tool's name is known. Of a group's
	/// notice: what it says, as a sentence.
	public let line: String?
	/// How a tool call ended; absent while it runs.
	public let failed: Bool?
	/// Of a `decision`: how a permission dialog ended; `ts` says when.
	public let decision: WireLogDecision?
	public let files: [WireLogFile]?

	public init(chat: String, key: UInt64, n: UInt64?, rev: UInt64, source: String?, kind: String, state: String?, why: String?, about: UInt64?, request: String?, ts: Int64, erased: Bool?, message: WireMessage?, name: String?, line: String?, failed: Bool?, decision: WireLogDecision?, files: [WireLogFile]?) {
		self.chat = chat
		self.key = key
		self.n = n
		self.rev = rev
		self.source = source
		self.kind = kind
		self.state = state
		self.why = why
		self.about = about
		self.request = request
		self.ts = ts
		self.erased = erased
		self.message = message
		self.name = name
		self.line = line
		self.failed = failed
		self.decision = decision
		self.files = files
	}
}

/// `page`'s answer.
public struct WireLogPage: Codable, Equatable, Sendable {
	/// Oldest first; on the newest page those still waiting for a place come last.
	public let rows: [WireLogRow]
	/// There are older rows.
	public let more: Bool?
	public let at: WireLogPlace

	public init(rows: [WireLogRow], more: Bool?, at: WireLogPlace) {
		self.rows = rows
		self.more = more
		self.at = at
	}
}

/// `changes`' answer.
public struct WireLogChanges: Codable, Equatable, Sendable {
	/// The log asked has not come as far as the app has: keep what is there.
	public let behind: Bool?
	/// The place is not one of this log: read its chats anew.
	public let anew: Bool?
	public let rows: [WireLogRow]?
	/// Every chat described anew or with new rows.
	public let chats: [WireLogChat]?
	/// The deleted chats' IDs.
	public let gone: [String]?
	/// Ask after this next; at once with `more`.
	public let at: WireLogPlace?
	public let more: Bool?
	/// As a computer's `earlier`, with `at`.
	public let earlier: UInt32?

	public init(behind: Bool?, anew: Bool?, rows: [WireLogRow]?, chats: [WireLogChat]?, gone: [String]?, at: WireLogPlace?, more: Bool?, earlier: UInt32?) {
		self.behind = behind
		self.anew = anew
		self.rows = rows
		self.chats = chats
		self.gone = gone
		self.at = at
		self.more = more
		self.earlier = earlier
	}
}

/// `file`'s answer.
public struct WireLogFilePart: Codable, Equatable, Sendable {
	/// Base64, 512 KB at most; empty past its end, absent when it is not here (yet).
	public let data: String?

	public init(data: String?) {
		self.data = data
	}
}

public struct WireGroupInvite: Codable, Equatable, Sendable {
	/// As `group_add_person` names them.
	public let person: String
	public let name: String

	public init(person: String, name: String) {
		self.person = person
		self.name = name
	}
}

/// `group_people`'s answer: whom the owner can add to a group.
public struct WireGroupPeople: Codable, Equatable, Sendable {
	public let people: [WireGroupInvite]?

	public init(people: [WireGroupInvite]?) {
		self.people = people
	}
}

/// Why the worker refused a request about a project sandbox, before
/// anything reached it: `send_failed` and `*_result` carry it as `reason`
/// beside a `message` for people.
public enum WireRefusal: String, Codable, Equatable, Sendable {
	case stopped = "sandbox_stopped"
	case unreachable = "sandbox_unreachable"
	case unavailable = "sandbox_unavailable"
	case unsupported = "sandbox_unsupported"
	/// Too many calls into the sandbox at once: nothing reached it.
	case busy = "sandbox_busy"
	/// The sandbox is being made again on a new image: try once it runs.
	case updating = "sandbox_updating"
	/// The project is not shared with this person.
	case shareNone = "share_none"
	/// Only the sharer does this: stop, delete, and the sandbox's own.
	case sharerOnly = "sharer_only"
	case shareRevoked = "share_revoked"
	/// The sharer's worker cannot be reached.
	case peerUnreachable = "peer_unreachable"
	/// What shares do not do: teams or schedules across people, and the like.
	case peerUnsupported = "peer_unsupported"
	/// Only sandbox projects and their chats can be shared.
	case notSandbox = "not_sandbox"
	/// The folder is not a git repository; `make_git` makes it one.
	case notGit = "not_git"
	/// Only the admin's devices manage people.
	case adminOnly = "admin_only"
	/// The chat's agent is still starting: clients keep the message until it is ready.
	case starting
	/// Only the owner changes this, never an agent.
	case ownerOnly = "owner_only"
	/// What this target never takes: Claude or Git on the admin's project,
	/// Voice on any project.
	case sharingNotHere = "sharing_not_here"
	/// A person's Chats takes what the person has.
	case sharingChats = "sharing_chats"
	/// No such person, project, skill, server, vault, or item.
	case sharingUnknown = "sharing_unknown"
	/// Sharing is being changed elsewhere; nothing was changed.
	case sharingBusy = "sharing_busy"
	/// A made host is being changed, or its agents run (the sentence names
	/// them); one host is made at a time.
	case hostBusy = "host_busy"
	/// Making a host on a worker joined to no coordinator.
	case hostNeedsCoordinator = "host_needs_coordinator"
	/// Another worker's chat or agent, while that worker, or the one serving
	/// the app, has no link to the coordinator.
	case workerUnreachable = "worker_unreachable"
	/// What only the coordinator does, while this worker's link is down.
	case coordinatorUnreachable = "coordinator_unreachable"
	/// The chat's agent is still running on its computer.
	case chatRuns = "chat_runs"
	/// The coordinator's copy of the chat lacks files or messages.
	case copyLacks = "copy_lacks"
	/// Whether the coordinator's copy of the chat is whole can't be told.
	case copyUnclear = "copy_unclear"
	/// Which project a moving chat belongs to can't be told.
	case projectUnknown = "project_unknown"
	/// The project has no checkout there and cannot be cloned.
	case projectNoCheckout = "project_no_checkout"
	/// The chat already lives on, or is moving to, another computer.
	case chatMoved = "chat_moved"
	/// The chat's project file declares where it runs.
	case declared
	/// The chat's agent may not show this page.
	case pageNotShown = "page_not_shown"
	/// This chat or harness does not support the action.
	case actionUnsupported = "unsupported"
}
