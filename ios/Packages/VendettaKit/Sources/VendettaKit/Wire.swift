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
	/// Why the provider asks.
	public let reason: String?
	/// Absent while the dialog is open.
	public let decision: WireApprovalDecision?
	/// How it can be answered from here.
	public let answerable: WireAnswerable?

	public init(tool: String, title: String?, code: String?, path: String?, old: String?, new: String?, reason: String?, decision: WireApprovalDecision?, answerable: WireAnswerable?) {
		self.tool = tool
		self.title = title
		self.code = code
		self.path = path
		self.old = old
		self.new = new
		self.reason = reason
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

	public init(title: String, changes: [WireSecretChange]) {
		self.title = title
		self.changes = changes
	}
}

/// The agent that asks.
public struct WireSecretRequester: Codable, Equatable, Sendable {
	/// The agent's title.
	public let name: String
	public let provider: String?
	public let project: String?
	/// The container sandbox the agent runs in.
	public let sandbox: String?
	/// The person whose agent it is, for a vault the admin shares.
	public let person: String?

	public init(name: String, provider: String?, project: String?, sandbox: String?, person: String?) {
		self.name = name
		self.provider = provider
		self.project = project
		self.sandbox = sandbox
		self.person = person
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
	/// Every agent of its project, until the owner removes it in Settings.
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
	/// When it expires undecided.
	public let expires_ms: Int64
	/// The ways to allow, the first the default.
	public let choices: [WireSecretChoice]
	/// Deny's button.
	public let deny: String
	/// Absent while open.
	public let decision: WireSecretDecision?

	public init(request: String, access: WireSecretAccess, requester: WireSecretRequester, items: [WireSecretItem]?, save: WireSecretSave?, ask: WireSecretAsk?, confirm: WireSecretConfirm?, reason: String?, command: String?, expires_ms: Int64, choices: [WireSecretChoice], deny: String, decision: WireSecretDecision?) {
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
	/// Another person a share lets prompt (docs/protocol.md, "Shares"):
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

/// A spoken note on a marked send, or its spoken text.
public struct WireSpoken: Codable, Equatable, Sendable {
	/// The mark it is the note of; absent for the message's own text.
	public let mark: UInt32?
	/// The recording, live only: `fetch` serves it until the plugin restarts.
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
	/// The agent waits for a typed reply to this message.
	public let reply_prompt: Bool?
	public let reply_to: String?
	public let blobs: [WireBlobRef]?
	public let client_id: String?
	public let outcome: WireOutcome?
	/// Why the worker refused this owner message, on a `rejected` outcome.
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
	/// Read back from the agent's transcript: never unread, and a live copy wins.
	public let history: Bool?
	/// A worker's note, such as an agent reloaded for new tools, or anything
	/// a muted agent's chat gets but an approval: a message that never
	/// pushes, counts as unread, or badges.
	public let quiet: Bool?
	/// Web links in the text, in order and without repeats.
	public let links: [String]?
	/// Content keys: a history message sharing one with a live message is
	/// the same message.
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

	public init(id: String, topic: String?, from: WireSender, ts: Int64, kind: WireKind, text: String, format: WireTextFormat, bold: [[UInt32]]?, responses: [String]?, thinking: [UInt32]?, progress: WireProgress?, progress_update: WireProgressUpdate?, progress_item: WireProgressItemRef?, buttons: [[WireButton]]?, question: WireQuestion?, answered: WireAnswered?, approval: WireApproval?, secret: WireSecretCard?, reply_prompt: Bool?, reply_to: String?, blobs: [WireBlobRef]?, client_id: String?, outcome: WireOutcome?, reason: String?, receipt: WireReceipt?, cancellable: Bool?, edited: Int64?, transcript: String?, interrupted: Bool?, history: Bool?, quiet: Bool?, links: [String]?, same: [String]?, alert: WireAlertSound?, page: String?, timer: WireTimer?, anchor: String?, refs: [WireRef]?, origin: WireOrigin?, rev: UInt64?, marks: [WireMark]?, marked: [WireBlobRef]?, spoken: [WireSpoken]?, page_marks: [WirePageMarkShown]?, note: WireNote?) {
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
		self.progress = progress
		self.progress_update = progress_update
		self.progress_item = progress_item
		self.buttons = buttons
		self.question = question
		self.answered = answered
		self.approval = approval
		self.secret = secret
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
		self.links = links
		self.same = same
		self.alert = alert
		self.page = page
		self.timer = timer
		self.anchor = anchor
		self.refs = refs
		self.origin = origin
		self.rev = rev
		self.marks = marks
		self.marked = marked
		self.spoken = spoken
		self.page_marks = page_marks
		self.note = note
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
	/// Every response that is thinking, by index, ascending.
	public let thinking: [UInt32]?
	/// The message's web links and references after the change, in full.
	public let links: [String]?
	public let refs: [WireRef]?
	public let edited: Int64

	public init(topic: String?, id: String, base: UInt64, rev: UInt64, from: UInt32, responses: [String], same: [String], thinking: [UInt32]?, links: [String]?, refs: [WireRef]?, edited: Int64) {
		self.topic = topic
		self.id = id
		self.base = base
		self.rev = rev
		self.from = from
		self.responses = responses
		self.same = same
		self.thinking = thinking
		self.links = links
		self.refs = refs
		self.edited = edited
	}
}

/// The owner's Retry on a chat whose `history` is `failed`: the server reads
/// its history again at once. No reply; the topic's `history` says how it went.
public struct WireRetryHistory: Codable, Equatable, Sendable {
	public let topic: String

	public init(topic: String) {
		self.topic = topic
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
	/// The project's sandbox, when it is a sandbox project.
	public let sandbox: WireAgentSandbox?
	/// The project record this group is (`agents projects`' `id`), by which
	/// groups are keyed; absent for another person's shared project, whose
	/// ids are theirs.
	public let project_id: String?

	public init(id: String, name: String, shared_by: String?, sandbox: WireAgentSandbox?, project_id: String?) {
		self.id = id
		self.name = name
		self.shared_by = shared_by
		self.sandbox = sandbox
		self.project_id = project_id
	}
}

/// Whether another person's worker answers.
public enum WirePeerState: String, Codable, Equatable, Sendable {
	case linked
	/// What it shows is the last it reported, and it takes no input.
	case unreachable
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

/// A share this person gave (`shares` `list`).
public struct WireShare: Codable, Equatable, Sendable {
	public let id: String
	/// The sandbox project shared.
	public let project: String
	/// The person's name and display name.
	public let person: String
	public let name: String
	public let created_ms: Int64

	public init(id: String, project: String, person: String, name: String, created_ms: Int64) {
		self.id = id
		self.project = project
		self.person = person
		self.name = name
		self.created_ms = created_ms
	}
}

/// A share another person gave this one.
public struct WireReceivedShare: Codable, Equatable, Sendable {
	public let id: String
	public let project: String
	/// The shared project's group here.
	public let group: String?
	/// The sharer's display name.
	public let by: String
	/// The sharer's person name, which `canvas_color` takes with the project.
	public let person: String
	public let state: WirePeerState

	public init(id: String, project: String, group: String?, by: String, person: String, state: WirePeerState) {
		self.id = id
		self.project = project
		self.group = group
		self.by = by
		self.person = person
		self.state = state
	}
}

/// `shares` `list` and the `shares` event.
public struct WireShares: Codable, Equatable, Sendable {
	public let given: [WireShare]
	public let received: [WireReceivedShare]

	public init(given: [WireShare], received: [WireReceivedShare]) {
		self.given = given
		self.received = received
	}
}

/// A person on this host: one the admin added, or the admin.
public struct WirePerson: Codable, Equatable, Sendable {
	/// Their name on this host; what shares name.
	public let name: String
	public let display_name: String
	public let admin: Bool
	/// This device's own person.
	public let me: Bool
	public let state: WirePeerState

	public init(name: String, display_name: String, admin: Bool, me: Bool, state: WirePeerState) {
		self.name = name
		self.display_name = display_name
		self.admin = admin
		self.me = me
		self.state = state
	}
}

public enum WireJobKind: String, Codable, Equatable, Sendable {
	case peopleAdd = "people_add"
	case peopleUpdate = "people_update"
	case peopleRemove = "people_remove"
	case projectCreate = "project_create"
	/// A project's origin cloned on a worker, for a launch there.
	case projectClone = "project_clone"
	case projectRemove = "project_remove"
	case sandboxRecreate = "sandbox_recreate"
	case sandboxesUpdate = "sandboxes_update"
	case hostCreate = "host_create"
	case hostStart = "host_start"
	case hostStop = "host_stop"
	case hostUpdate = "host_update"
	case hostDestroy = "host_destroy"
}

public enum WireJobState: String, Codable, Equatable, Sendable {
	case running
	case done
	case failed
}

/// `people` `connect`: how a person connects a device.
public struct WireConnect: Codable, Equatable, Sendable {
	public let url: String
	public let code: String
	/// What the QR code holds.
	public let qr: String
	public let expires_ms: Int64
	/// What Copy invite copies.
	public let invite: String
	/// The port address, only while their address needs fixing.
	public let fallback_url: String?

	public init(url: String, code: String, qr: String, expires_ms: Int64, invite: String, fallback_url: String?) {
		self.url = url
		self.code = code
		self.qr = qr
		self.expires_ms = expires_ms
		self.invite = invite
		self.fallback_url = fallback_url
	}
}

/// A slow step's job: a person or a sandbox project being added,
/// updated, or removed.
public struct WireJob: Codable, Equatable, Sendable {
	public let id: String
	public let kind: WireJobKind
	/// The person whose Vendetta it acts in; none for the admin's own,
	/// such as a person being added.
	public let person: String?
	/// The person or project it makes or removes.
	public let target: String
	/// The step it is on, or ended on; one of `steps`. None until the
	/// first step starts.
	public let step: String?
	public let steps: [String]
	/// Each of `steps` in words, as this job means it.
	public let labels: [String]?
	/// `step` in words, or "Starting" before the first.
	public let step_label: String?
	public let state: WireJobState
	/// Why it failed: the step's command and output, for people.
	public let error: String?
	public let started_ms: Int64
	public let ended_ms: Int64?
	/// What it does in words, when its kind's are not enough: "Turn on
	/// Claude for Ana". Shown in place of the kind's.
	public let title: String?
	/// How an added person connects a device, on their `people_add` once
	/// done and their Vendetta linked; `connect` makes a new code.
	public let connect: WireConnect?

	public init(id: String, kind: WireJobKind, person: String?, target: String, step: String?, steps: [String], labels: [String]?, step_label: String?, state: WireJobState, error: String?, started_ms: Int64, ended_ms: Int64?, title: String?, connect: WireConnect?) {
		self.id = id
		self.kind = kind
		self.person = person
		self.target = target
		self.step = step
		self.steps = steps
		self.labels = labels
		self.step_label = step_label
		self.state = state
		self.error = error
		self.started_ms = started_ms
		self.ended_ms = ended_ms
		self.title = title
		self.connect = connect
	}
}

public enum WireSandboxProjectState: String, Codable, Equatable, Sendable {
	case running
	case stopped
	case unreachable
	case unavailable
	/// Listed, not made yet (a job may be making it).
	case absent
	/// Being made again on a new image, its volumes kept.
	case updating
	/// Not read yet: the worker just started, and says within seconds.
	case starting
}

/// Someone a project is shared with, and the share's id.
public struct WireSharedWith: Codable, Equatable, Sendable {
	public let person: String
	public let display_name: String
	public let share: String

	public init(person: String, display_name: String, share: String) {
		self.person = person
		self.display_name = display_name
		self.share = share
	}
}

/// One of this person's projects.
public struct WireMyProject: Codable, Equatable, Sendable {
	public let name: String
	public let sandbox: Bool
	/// A sandbox project's sandbox.
	public let state: WireSandboxProjectState?
	/// A host project's folder, which "Move into a sandbox" passes to
	/// `projects` `create {from: {existing}}`.
	public let folder: String?
	public let shared_with: [WireSharedWith]

	public init(name: String, sandbox: Bool, state: WireSandboxProjectState?, folder: String?, shared_with: [WireSharedWith]) {
		self.name = name
		self.sandbox = sandbox
		self.state = state
		self.folder = folder
		self.shared_with = shared_with
	}
}

/// This device's person and their projects.
public struct WireOverviewMe: Codable, Equatable, Sendable {
	public let name: String
	public let display_name: String
	public let admin: Bool
	/// "3 projects · 1 shared with Ana".
	public let line: String
	/// Sandbox projects first; never the Master's.
	public let projects: [WireMyProject]

	public init(name: String, display_name: String, admin: Bool, line: String, projects: [WireMyProject]) {
		self.name = name
		self.display_name = display_name
		self.admin = admin
		self.line = line
		self.projects = projects
	}
}

public enum WireSharingKind: String, Codable, Equatable, Sendable {
	case claude
	/// The admin's Codex (ChatGPT) login, from the target's Claude source.
	case codex
	/// The admin's Antigravity (Google) login, likewise.
	case agy
	case git
	case voice
	case skill
	/// Every tool of an MCP server.
	case mcp
	/// One tool of an MCP server (`tool:SERVER/TOOL`).
	case tool
	case vault
	case item
}

/// Where a shared item comes from, widest first.
public enum WireSharingSource: String, Codable, Equatable, Sendable {
	case everyone
	case person
	case project
}

public enum WireSharingState: String, Codable, Equatable, Sendable {
	case ok
	/// Their sandbox has its own of that name, which wins.
	case own
	/// The admin's side has none now.
	case unavailable
	/// The admin no longer has it; it serves nothing.
	case gone
}

/// Where a Claude login comes from: this worker's own, or the coordinator's.
public enum WireLoginSource: String, Codable, Equatable, Sendable {
	case own
	case coordinator
}

/// A Claude item's source: `sharing` `login` changes it on the list's own target.
public struct WireSharingLogin: Codable, Equatable, Sendable {
	/// The source it uses now.
	public let uses: WireLoginSource
	/// The source named on this list's own target; none: the worker's default.
	public let here: WireLoginSource?
	/// The worker's default (`[claude] login`) now.
	public let `default`: WireLoginSource
	/// Whether to offer the choice: joined to a coordinator, or a source named.
	public let choose: Bool

	public init(uses: WireLoginSource, here: WireLoginSource?, default: WireLoginSource, choose: Bool) {
		self.uses = uses
		self.here = here
		self.default = `default`
		self.choose = choose
	}
}

/// One resolved entry of a Sharing list.
public struct WireSharingItem: Codable, Equatable, Sendable {
	/// As the store keeps it: `claude`, `skill:humanizer`, `vault:pass://ID`.
	public let what: String
	public let kind: WireSharingKind
	public let title: String
	public let detail: String?
	public let sources: [WireSharingSource]
	/// Set on the target this list belongs to: its switch turns it off.
	/// One that is not is dimmed ("From Everyone").
	public let here: Bool
	public let state: WireSharingState
	/// Running sandboxes that take it when next restarted.
	public let restart: [String]?
	/// Your own agents' or project's Claude, which they always have: no
	/// switch, only its source.
	public let always: Bool?
	/// Claude's: where its login comes from.
	public let login: WireSharingLogin?

	public init(what: String, kind: WireSharingKind, title: String, detail: String?, sources: [WireSharingSource], here: Bool, state: WireSharingState, restart: [String]?, always: Bool?, login: WireSharingLogin?) {
		self.what = what
		self.kind = kind
		self.title = title
		self.detail = detail
		self.sources = sources
		self.here = here
		self.state = state
		self.restart = restart
		self.always = always
		self.login = login
	}
}

/// The Everyone row: what every person and sandbox project gets.
public struct WireEveryoneSharing: Codable, Equatable, Sendable {
	public let sharing: [WireSharingItem]
	public let line: String

	public init(sharing: [WireSharingItem], line: String) {
		self.sharing = sharing
		self.line = line
	}
}

/// This worker's own agents' list: skills and tools picked for them, and
/// their Claude's source while there is a choice.
public struct WireHostSharing: Codable, Equatable, Sendable {
	public let sharing: [WireSharingItem]

	public init(sharing: [WireSharingItem]) {
		self.sharing = sharing
	}
}

public enum WirePersonStatus: String, Codable, Equatable, Sendable {
	/// Their Vendetta is linked.
	case online
	/// Their workers are stopped or cannot be reached.
	case offline
	/// An add job runs or failed: `setup` says which.
	case settingUp = "setting_up"
	case removing
}

/// The add job of a person being set up.
public struct WirePersonSetup: Codable, Equatable, Sendable {
	public let job: String
	public let step: String?
	public let state: WireJobState
	public let error: String?

	public init(job: String, step: String?, state: WireJobState, error: String?) {
		self.job = job
		self.step = step
		self.state = state
		self.error = error
	}
}

public enum WireAddressState: String, Codable, Equatable, Sendable {
	case live
	/// Served, but not live yet: `fix` says what to do.
	case fix
	case offline
}

/// A person's one address.
public struct WireAddress: Codable, Equatable, Sendable {
	public let state: WireAddressState
	public let url: String

	public init(state: WireAddressState, url: String) {
		self.state = state
		self.url = url
	}
}

/// One thing to do: open `url`, or copy `copy`.
public struct WireFixStep: Codable, Equatable, Sendable {
	public let label: String
	public let detail: String?
	public let url: String?
	public let copy: String?

	public init(label: String, detail: String?, url: String?, copy: String?) {
		self.label = label
		self.detail = detail
		self.url = url
		self.copy = copy
	}
}

/// What makes a person's address live, as a list (never numbered).
public struct WireAddressFix: Codable, Equatable, Sendable {
	public let title: String
	public let steps: [WireFixStep]
	public let note: String?

	public init(title: String, steps: [WireFixStep], note: String?) {
		self.title = title
		self.steps = steps
		self.note = note
	}
}

/// A project of a person's, or one of this person's shared with them.
public struct WirePersonProject: Codable, Equatable, Sendable {
	public let name: String
	/// Their name, or `me` for one of this person's shared with them.
	public let owner: String
	/// Theirs and shared with this person.
	public let shared_with_me: Bool?
	/// The share's id: received for theirs, given for this person's.
	public let share: String?
	public let state: WireSandboxProjectState

	public init(name: String, owner: String, shared_with_me: Bool?, share: String?, state: WireSandboxProjectState) {
		self.name = name
		self.owner = owner
		self.shared_with_me = shared_with_me
		self.share = share
		self.state = state
	}
}

/// A person on People. On a person's own devices only `name`,
/// `display_name`, `status`, and `projects` are set; on the admin's, all.
public struct WireOverviewPerson: Codable, Equatable, Sendable {
	public let name: String
	public let display_name: String
	public let status: WirePersonStatus
	public let setup: WirePersonSetup?
	/// Their Vendetta runs another build than the admin's: offer Update.
	public let outdated: Bool?
	/// "Their own Master".
	public let master: Bool?
	/// What to ask before turning their Master off.
	public let master_off_confirm: String?
	public let address: WireAddress?
	/// While `address.state` is `fix`: the steps, drawn as a list.
	public let fix: WireAddressFix?
	/// Their connected accounts in one line ("GitHub ana-k"); none when
	/// none is connected.
	public let account: String?
	/// What People prints under the name.
	public let line: String?
	/// Theirs, then the admin's shared with them. Never their Master's.
	public let projects: [WirePersonProject]
	/// Each of their projects' resolved list.
	public let project_sharing: [String: [WireSharingItem]]?
	/// Their resolved list: Everyone's and theirs.
	public let sharing: [WireSharingItem]?

	public init(name: String, display_name: String, status: WirePersonStatus, setup: WirePersonSetup?, outdated: Bool?, master: Bool?, master_off_confirm: String?, address: WireAddress?, fix: WireAddressFix?, account: String?, line: String?, projects: [WirePersonProject], project_sharing: [String: [WireSharingItem]]?, sharing: [WireSharingItem]?) {
		self.name = name
		self.display_name = display_name
		self.status = status
		self.setup = setup
		self.outdated = outdated
		self.master = master
		self.master_off_confirm = master_off_confirm
		self.address = address
		self.fix = fix
		self.account = account
		self.line = line
		self.projects = projects
		self.project_sharing = project_sharing
		self.sharing = sharing
	}
}

/// Which rows a Sharing list shows at all.
public struct WireSharingAvailable: Codable, Equatable, Sendable {
	public let claude: Bool
	public let git: Bool
	public let voice: Bool
	public let skills: Bool
	public let passwords: Bool

	public init(claude: Bool, git: Bool, voice: Bool, skills: Bool, passwords: Bool) {
		self.claude = claude
		self.git = git
		self.voice = voice
		self.skills = skills
		self.passwords = passwords
	}
}

/// On a person's devices: what the admin gives them, never a switch.
public struct WireAdminSharing: Codable, Equatable, Sendable {
	public let name: String
	public let display_name: String
	public let sharing: [WireSharingItem]
	public let project_sharing: [String: [WireSharingItem]]?

	public init(name: String, display_name: String, sharing: [WireSharingItem], project_sharing: [String: [WireSharingItem]]?) {
		self.name = name
		self.display_name = display_name
		self.sharing = sharing
		self.project_sharing = project_sharing
	}
}

/// `people_overview` (People `overview` and the `people_overview` frame): one
/// read for People, a person, and each project screen. On the admin's
/// devices `everyone`, `projects`, `available`, and `jobs` are set; on a
/// person's, `admin` (what the admin gives them, read-only) instead.
public struct WirePeopleOverview: Codable, Equatable, Sendable {
	public let me: WireOverviewMe
	public let everyone: WireEveryoneSharing?
	/// The agents this worker starts on its own host.
	public let host: WireHostSharing?
	public let people: [WireOverviewPerson]
	/// Each of the admin's sandbox projects' resolved list.
	public let projects: [String: [WireSharingItem]]?
	public let available: WireSharingAvailable?
	public let jobs: [WireJob]?
	public let admin: WireAdminSharing?

	public init(me: WireOverviewMe, everyone: WireEveryoneSharing?, host: WireHostSharing?, people: [WireOverviewPerson], projects: [String: [WireSharingItem]]?, available: WireSharingAvailable?, jobs: [WireJob]?, admin: WireAdminSharing?) {
		self.me = me
		self.everyone = everyone
		self.host = host
		self.people = people
		self.projects = projects
		self.available = available
		self.jobs = jobs
		self.admin = admin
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

/// A login a new agent of a harness can start on here, as the Login row
/// names it ("Claude · This worker").
public struct WireLaunchLogin: Codable, Equatable, Sendable {
	public let provider: WireLoginProvider
	public let source: WireLoginSource
	public let label: String

	public init(provider: WireLoginProvider, source: WireLoginSource, label: String) {
		self.provider = provider
		self.source = source
		self.label = label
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

/// One store entry: `to` gets `what`.
public struct WireSharingEntry: Codable, Equatable, Sendable {
	public let to: String
	public let what: String

	public init(to: String, what: String) {
		self.to = to
		self.what = what
	}
}

/// `sharing` `set`'s answer.
public struct WireSharingSetResult: Codable, Equatable, Sendable {
	public let entry: WireSharingEntry
	public let on: Bool

	public init(entry: WireSharingEntry, on: Bool) {
		self.entry = entry
		self.on = on
	}
}

/// `sharing` `login`'s answer.
public struct WireSharingLoginResult: Codable, Equatable, Sendable {
	public let entry: WireSharingEntry
	/// `own`, `coordinator`, or `default`.
	public let login: String

	public init(entry: WireSharingEntry, login: String) {
		self.entry = entry
		self.login = login
	}
}

public enum WireSourcesPlugin: String, Codable, Equatable, Sendable {
	case running
	case unavailable
}

public enum WireSourceState: String, Codable, Equatable, Sendable {
	case ok
	/// Cannot be shared: `reason` says why.
	case refused
	case failed
	/// The target has its own of that name.
	case own
	/// A vault of a locked provider.
	case locked
}

public struct WireSourceItem: Codable, Equatable, Sendable {
	public let what: String
	public let title: String
	public let detail: String?
	public let state: WireSourceState
	public let reason: String?
	/// Resolved for the target asked about.
	public let on: Bool
	public let sources: [WireSharingSource]?

	public init(what: String, title: String, detail: String?, state: WireSourceState, reason: String?, on: Bool, sources: [WireSharingSource]?) {
		self.what = what
		self.title = title
		self.detail = detail
		self.state = state
		self.reason = reason
		self.on = on
		self.sources = sources
	}
}

/// `sharing` `sources`: what a picker lists.
public struct WireSharingSources: Codable, Equatable, Sendable {
	public let plugin: WireSourcesPlugin
	public let items: [WireSourceItem]

	public init(plugin: WireSourcesPlugin, items: [WireSourceItem]) {
		self.plugin = plugin
		self.items = items
	}
}

public struct WireSearchItem: Codable, Equatable, Sendable {
	public let what: String
	public let title: String
	public let detail: String?
	public let on: Bool

	public init(what: String, title: String, detail: String?, on: Bool) {
		self.what = what
		self.title = title
		self.detail = detail
		self.on = on
	}
}

/// `sharing` `search`: single password items by title, never a value.
public struct WireSharingSearch: Codable, Equatable, Sendable {
	public let items: [WireSearchItem]

	public init(items: [WireSearchItem]) {
		self.items = items
	}
}

/// A symbol from the fixed set (`code`, `git`, `cloud`, `key`, `mic`,
/// `sparkles`, `server`, `person`, `box`; any other is drawn as `box`), or a
/// small PNG or SVG data URL.
public struct WireProviderIcon: Codable, Equatable, Sendable {
	public let symbol: String?
	public let image: String?

	public init(symbol: String?, image: String?) {
		self.symbol = symbol
		self.image = image
	}
}

/// How to connect: `device_code` (show `code`, open `url`), `open_url`, or
/// `secret` (a field labelled `label`, sent with `submit`).
public struct WireProviderFlow: Codable, Equatable, Sendable {
	public let kind: String
	public let code: String?
	public let url: String?
	public let expires_ms: Int64?
	public let label: String?
	public let placeholder: String?
	public let help_url: String?

	public init(kind: String, code: String?, url: String?, expires_ms: Int64?, label: String?, placeholder: String?, help_url: String?) {
		self.kind = kind
		self.code = code
		self.url = url
		self.expires_ms = expires_ms
		self.label = label
		self.placeholder = placeholder
		self.help_url = help_url
	}
}

public struct WireProviderState: Codable, Equatable, Sendable {
	/// `not_connected`, `connecting`, `connected`, `error`, `shared`, `off`,
	/// `unavailable`, or one a newer client knows.
	public let status: String
	/// The account's name only.
	public let account: String?
	public let detail: String?
	/// While `connecting`.
	public let flow: WireProviderFlow?

	public init(status: String, account: String?, detail: String?, flow: WireProviderFlow?) {
		self.status = status
		self.account = account
		self.detail = detail
		self.flow = flow
	}
}

/// One item of a `new_project` source, from its `ui_action` reply.
public struct WireProviderItem: Codable, Equatable, Sendable {
	public let id: String
	public let title: String
	public let subtitle: String?
	public let `private`: Bool?
	public let updated_ms: Int64?
	public let clone_url: String

	public init(id: String, title: String, subtitle: String?, private: Bool?, updated_ms: Int64?, clone_url: String) {
		self.id = id
		self.title = title
		self.subtitle = subtitle
		self.private = `private`
		self.updated_ms = updated_ms
		self.clone_url = clone_url
	}
}

/// How a sandbox project began.
public enum WireSandboxOrigin: String, Codable, Equatable, Sendable {
	/// A folder the person brought.
	case existing
	case new
	case clone
	/// A sandbox of a host's own Vendetta.
	case attached
}

/// A sandbox project (`projects` `list`).
public struct WireSandboxProject: Codable, Equatable, Sendable {
	public let name: String
	public let state: WireSandboxProjectState
	/// The person's checkout it was cloned from.
	public let repo: String
	public let origin: WireSandboxOrigin
	/// It runs the image the person's Vendetta builds now.
	public let image_current: Bool
	/// Its memory limit; none when neither it nor `[sandboxes]` sets one.
	public let memory: String?
	/// Live agents in it.
	public let agents: UInt32
	/// Its branches not yet fetched into `repo`.
	public let unfetched: [String]?
	public let shares: [WireShareTo]?
	public let error: String?
	/// The host it runs on (`[hosts]`); none for this host.
	public let host: String?

	public init(name: String, state: WireSandboxProjectState, repo: String, origin: WireSandboxOrigin, image_current: Bool, memory: String?, agents: UInt32, unfetched: [String]?, shares: [WireShareTo]?, error: String?, host: String?) {
		self.name = name
		self.state = state
		self.repo = repo
		self.origin = origin
		self.image_current = image_current
		self.memory = memory
		self.agents = agents
		self.unfetched = unfetched
		self.shares = shares
		self.error = error
		self.host = host
	}
}

/// A host a new sandbox project can run on (`projects` `list`'s `hosts`).
public struct WireSandboxHost: Codable, Equatable, Sendable {
	public let name: String
	public let tags: [String]?

	public init(name: String, tags: [String]?) {
		self.name = name
		self.tags = tags
	}
}

/// The `vendetta.toml` that declares an agent: always running, paused by a
/// stop, failed after a crash loop until the owner starts it; one whose file
/// lets it stop while idle is idle-stopped until something prompts it.
public struct WireDeclared: Codable, Equatable, Sendable {
	/// The project folder.
	public let folder: String
	/// Its id in the file.
	public let id: String
	public let paused: Bool
	/// Stopped while idle: a prompt, schedule, or team update starts it.
	public let idle_stopped: Bool
	/// Why it failed: `crash_loop` or `start_uncertain`.
	public let failed: String?

	public init(folder: String, id: String, paused: Bool, idle_stopped: Bool, failed: String?) {
		self.folder = folder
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

/// An agent or schedule a trusted project file added, waiting for approval.
public struct WirePendingItem: Codable, Equatable, Sendable {
	/// `agent` or `schedule`.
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
	/// Agents and schedules added to the trusted file since it was trusted:
	/// none runs until the owner approves it (`approve_project_item`).
	public let pending: [WirePendingItem]?

	public init(folder: String, project: String, hash: String?, state: WireProjectFileState, trusted: Bool?, error: String?, agents: [WireDeclaredAgent]?, schedules: [WireFileSchedule]?, pending: [WirePendingItem]?) {
		self.folder = folder
		self.project = project
		self.hash = hash
		self.state = state
		self.trusted = trusted
		self.error = error
		self.agents = agents
		self.schedules = schedules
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

/// Whether a chat's history could be read (`Topic::history`).
public enum WireTopicHistory: String, Codable, Equatable, Sendable {
	/// The read failed; the server reads it again later, or now at `retry_history`.
	case failed
	/// The owner asked to read it again; it ends read (absent) or `failed`.
	case retrying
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

/// A new agent's start, on its chat until the agent is ready.
public struct WireStart: Codable, Equatable, Sendable {
	public let phase: WireStartPhase
	/// The sentence to show: what waits on the owner, or why it failed.
	public let reason: String?
	/// When this phase began.
	public let since_ms: Int64
	/// `agents retry {topic}` runs the start again; only while failed.
	public let retry: Bool?
	/// A manager's start, which reports no `waiting` or `needs_you`.
	public let manager: Bool?

	public init(phase: WireStartPhase, reason: String?, since_ms: Int64, retry: Bool?, manager: Bool?) {
		self.phase = phase
		self.reason = reason
		self.since_ms = since_ms
		self.retry = retry
		self.manager = manager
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
	/// The chats of the managers whose teams this agent is in, oldest first.
	public let managers: [String]?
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
	/// While `running` a turn (not `background`): when the turn began, by the
	/// worker, so its elapsed time reads the same on every client and open;
	/// live state, never history.
	public let turn_started_ms: Int64?
	/// When the owner's Stop reached its agent, while it has not exited: clients
	/// show it stopping, and Force stop (`agents force_stop`) once
	/// `FORCE_STOP_AFTER_MS` passed; live state, never history.
	public let stopping_ms: Int64?
	/// Its agent runs an older build of its harness than a launch starts now:
	/// clients show "update available" with Restart (`agents restart`); live
	/// state, never history.
	public let stale_build: WireStaleBuild?
	/// Its conversation's history could not be read from its transcript
	/// (`failed`), or is being read again at the owner's `retry_history`
	/// (`retrying`); absent once read. Clients show "Couldn't load this chat's
	/// history" with Retry while `failed`, never an empty chat; live state,
	/// never history.
	public let history: WireTopicHistory?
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
	/// and command mode's `looking_at` name it; absent while none is bound.
	public let conversation: String?
	/// The chat's conversation as every endpoint of a coordinator's fleet
	/// names it alike, its worker's id with it: the coordinator's app and
	/// each worker's give the same chat their own `id`, so a client that
	/// switches endpoints finds its chats again by this. Absent while none is
	/// bound.
	public let fleet_key: String?

	public init(id: String, title: String, state: WireTopicState, group: String?, master: Bool, manager: Bool, managers: [String]?, read: String, created_ms: Int64, avatar: WireAvatar?, tools: [WireToolCall]?, subagents: [WireSubagent]?, pins: [WirePin]?, muted: Bool, kept: Bool, ephemeral: Bool, reload_pending: Bool, stale_ms: Int64?, limit_resets_ms: Int64?, background: WireTopicBackground?, turn_started_ms: Int64?, stopping_ms: Int64?, stale_build: WireStaleBuild?, history: WireTopicHistory?, ended: String?, deletes_ms: Int64?, sandbox: WireAgentSandbox?, worker: WireTopicWorker?, checkout: WireTopicCheckout?, declared: WireDeclared?, shared: WireSharedFrom?, shares: [WireShareTo]?, start: WireStart?, conversation: String?, fleet_key: String?) {
		self.id = id
		self.title = title
		self.state = state
		self.group = group
		self.master = master
		self.manager = manager
		self.managers = managers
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
		self.turn_started_ms = turn_started_ms
		self.stopping_ms = stopping_ms
		self.stale_build = stale_build
		self.history = history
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
	}
}

/// A page or app the owner put on their phone's or browser's Home Screen, as
/// its file now is. Every device of the owner sees the same list.
public struct WireHomePin: Codable, Equatable, Sendable {
	/// The page's file name without `.html`, as [`Pin::page`].
	public let page: String
	/// Its `<title>`, or its file name made readable.
	public let title: String
	/// The blob ID `fetch` returns its current content for.
	public let blob: String
	/// `SOURCE/ID` of the app the page is an instance of; absent for a page an
	/// agent wrote.
	public let app: String?
	/// A plugin-UI icon name, as an app's manifest names it; absent when the
	/// page names none.
	public let icon: String?
	/// A line the page keeps in its saved state as `glance`, such as today's
	/// sets; at most [`MAX_GLANCE_CHARS`] characters.
	public let glance: String?
	/// The chat its sends go to: where it was last delivered or pinned;
	/// absent for the root chat.
	public let topic: String?

	public init(page: String, title: String, blob: String, app: String?, icon: String?, glance: String?, topic: String?) {
		self.page = page
		self.title = title
		self.blob = blob
		self.app = app
		self.icon = icon
		self.glance = glance
		self.topic = topic
	}
}

/// The `home` event: every Home Screen pin, in the order they were pinned,
/// replacing the last list.
public struct WireHome: Codable, Equatable, Sendable {
	public let pins: [WireHomePin]

	public init(pins: [WireHomePin]) {
		self.pins = pins
	}
}

public struct WireQueueItem: Codable, Equatable, Sendable {
	public let id: String
	public let text: String

	public init(id: String, text: String) {
		self.id = id
		self.text = text
	}
}

/// An agent chat's messages waiting for the end of the agent's turn.
public struct WireQueue: Codable, Equatable, Sendable {
	public let topic: String
	public let items: [WireQueueItem]
	/// The item handed to the agent whose turn is still going.
	public let sending: String?
	/// A refused message stopped the queue until the owner resumes it.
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
	/// Replies are rewritten for listening, so clients send them whole.
	public let narration_rewrite: Bool
	/// Voice can be transcribed, which spoken marks need.
	public let transcription: Bool?
	/// The most voice one send carries, in seconds: one note, or all of a
	/// marked send's clips together. Clients stop recording there and send.
	public let voice_max_seconds: UInt32
	/// The VAPID public key (base64url) a browser subscribes to Web Push
	/// with; absent while Web Push is off.
	public let web_push_key: String?
	/// This device's person is the admin: it manages people (People).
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

	public init(personal_hub: Bool, narration: Bool, narration_rewrite: Bool, transcription: Bool?, voice_max_seconds: UInt32, web_push_key: String?, admin: Bool?, live_activities: Bool?, voice_conversation: Bool?, worker_outdated: Bool?, deflate_stream: Bool?) {
		self.personal_hub = personal_hub
		self.narration = narration
		self.narration_rewrite = narration_rewrite
		self.transcription = transcription
		self.voice_max_seconds = voice_max_seconds
		self.web_push_key = web_push_key
		self.admin = admin
		self.live_activities = live_activities
		self.voice_conversation = voice_conversation
		self.worker_outdated = worker_outdated
		self.deflate_stream = deflate_stream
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
	/// Its `wss://…/v1`, on the coordinator's app only; absent for a worker
	/// with no app endpoint, which apps never fall back to.
	public let url: String?
	/// Whether the coordinator hears it now.
	public let state: WireWorkerState

	public init(id: String, name: String, os: String?, icon: String?, url: String?, state: WireWorkerState) {
		self.id = id
		self.name = name
		self.os = os
		self.icon = icon
		self.url = url
		self.state = state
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
	/// The chats whose older messages the server holds past the snapshot's
	/// [`SNAPSHOT_MESSAGES`], by topic, `""` for the root chat: an `older`
	/// request reads them.
	public let older: [String]?
	/// Every worker of this server's coordinator, which a client connects to
	/// directly, with the same token, while the coordinator does not answer.
	/// Empty from a worker with no coordinator.
	public let workers: [WireWorkerAddress]?
	/// The id of the worker this endpoint is, while it has a coordinator:
	/// a client paired with it never falls back from it, and reads another
	/// worker's chats read-only. Absent on the coordinator's app and on a
	/// worker with no coordinator.
	public let self_worker: String?
	/// The owner's Home Screen pins, as the `home` event carries them.
	public let home: [WireHomePin]?

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures, harnesses: [WireHarness]?, groups: [WireGroup], topics: [WireTopic], messages: [WireMessage], root_read: String, queues: [WireQueue], progress: [WireAgentProgress]?, older: [String]?, workers: [WireWorkerAddress]?, self_worker: String?, home: [WireHomePin]?) {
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
		self.older = older
		self.workers = workers
		self.self_worker = self_worker
		self.home = home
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

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures, harnesses: [WireHarness]?, workers: [WireWorkerAddress]?, self_worker: String?) {
		self.epoch = epoch
		self.seq = seq
		self.device = device
		self.features = features
		self.harnesses = harnesses
		self.workers = workers
		self.self_worker = self_worker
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
	/// Vendetta's identity for the conversation, which notification links hash.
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
public struct WireProjectPlace: Codable, Equatable, Sendable {
	public let place: String
	/// A host (`host`: this one or another worker; also when absent) or
	/// a project's sandbox; pickers list hosts first.
	public let kind: WirePlaceKind?
	/// A sandbox's host by its worker's name; none for this host.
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
	/// The built-in Chats project: agents outside any repository.
	public let chats: Bool
	/// Its live agents.
	public let agents: UInt32
	/// Every place it could start on, `default_place` first.
	public let places: [WireProjectPlace]
	/// Its checkouts and worktrees, by which a project's chats are grouped.
	public let checkouts: [WireProjectCheckout]

	public init(id: String, name: String, color: UInt32, default_place: String, chats: Bool, agents: UInt32, places: [WireProjectPlace], checkouts: [WireProjectCheckout]) {
		self.id = id
		self.name = name
		self.color = color
		self.default_place = default_place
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

	public init(projects: [WireProjectChoice]) {
		self.projects = projects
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

	public init(id: String, name: String, login: WireLoginProvider?, source: WireLoginSource?) {
		self.id = id
		self.name = name
		self.login = login
		self.source = source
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

/// `agents set_choice`: the model and effort a chat's running agent was
/// moved to, the part not changed absent. `queued` when it waits for the
/// running turn to end; `saved` when its restores run with them too.
public struct WireAgentChoiceChange: Codable, Equatable, Sendable {
	public let model: String?
	public let effort: String?
	public let queued: Bool
	public let saved: Bool

	public init(model: String?, effort: String?, queued: Bool, saved: Bool) {
		self.model = model
		self.effort = effort
		self.queued = queued
		self.saved = saved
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

	public init(default_provider: String, ephemeral_after_ms: Int64, providers: [WireLaunchProvider], project_teams: [String: [String: WireLaunchChoice]]?, placement: [String: [String: WirePlacementVerdict]]?) {
		self.default_provider = default_provider
		self.ephemeral_after_ms = ephemeral_after_ms
		self.providers = providers
		self.project_teams = project_teams
		self.placement = placement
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

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, detail: String, updated_ms: Int64, topic: String?, conversation_key: String, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, sandbox: WireAgentSandbox?, declared: WireDeclared?, shared: WireSharedFrom?, peek: [WireOverviewMessage]?, todo: WireTodoProgress?, schedule: String?) {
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

/// Where a settings row's value comes from: a settings page's `toggle_row`
/// bound to a config key carries it as `source` (docs/dev/plugin-ui-settings.md,
/// "Where a value comes from"). `default`: neither layer sets it; `coordinator`:
/// the coordinator's shared layer ("From coordinator"); `here`: this worker's
/// config.toml ("Set here"). On the coordinator's own Settings, `coordinator`
/// is the shared layer every worker takes.
public enum WireSettingSource: String, Codable, Equatable, Sendable {
	case `default`
	case coordinator
	case here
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
	/// The chat's agent is still starting: clients queue the message instead.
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
	/// Another worker's chat, on a worker's own app: read-only there.
	case workerUnreachable = "worker_unreachable"
	/// What only the coordinator does, while this worker's link is down.
	case coordinatorUnreachable = "coordinator_unreachable"
}
