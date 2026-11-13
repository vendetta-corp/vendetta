// Generated from crates/app-wire/src/lib.rs by its wire_types_are_current test; do not edit.
import Foundation

/// A button that confirms something irreversible, or backs out.
public enum WireButtonRole: String, Codable, Equatable, Sendable {
	case destructive
	case cancel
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

/// Literal text with bold UTF-16 ranges.
public struct WireStyled: Codable, Equatable, Sendable {
	public let text: String
	public let bold: [[UInt32]]?

	public init(text: String, bold: [[UInt32]]?) {
		self.text = text
		self.bold = bold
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

	public init(step: UInt32?, steps: UInt32?, review: Bool, prompt: String, multi: Bool, freeform: Bool, options: [WireQuestionOption], actions: [WireButton], extras: [String], submits_on_pick: Bool, resolved: Bool?) {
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

public enum WirePlanStatus: String, Codable, Equatable, Sendable {
	case pending
	case active
	case done
	case blocked
	case abandoned
}

public struct WirePlanItem: Codable, Equatable, Sendable {
	public let text: String
	public let status: WirePlanStatus

	public init(text: String, status: WirePlanStatus) {
		self.text = text
		self.status = status
	}
}

public struct WirePlanPhase: Codable, Equatable, Sendable {
	public let name: String
	public let items: [WirePlanItem]

	public init(name: String, items: [WirePlanItem]) {
		self.name = name
		self.items = items
	}
}

/// The agent's todo list during a turn.
public struct WirePlan: Codable, Equatable, Sendable {
	public let title: String
	public let done: UInt32
	public let total: UInt32
	public let phases: [WirePlanPhase]

	public init(title: String, done: UInt32, total: UInt32, phases: [WirePlanPhase]) {
		self.title = title
		self.done = done
		self.total = total
		self.phases = phases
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
	/// A running turn: `responses`, then `plan` or `footer`.
	case progress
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

public enum WireOriginKind: String, Codable, Equatable, Sendable {
	/// Another agent, through `muxscope agent send`.
	case agent
	/// Muxscope itself: a manager's brief and its team's updates.
	case worker
	/// A schedule's run.
	case schedule
	/// The owner's dictation.
	case dictation
	/// Another person a share lets prompt (docs/protocol.md, "Shares"):
	/// `name` is their display name.
	case person
}

public enum WireOriginViaKind: String, Codable, Equatable, Sendable {
	case app
	case chooser
	case agent
	case dictation
	case schedule
}

/// What of a person's sent a prompt: their app or chooser, dictation, a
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

/// Who sent an owner-side message in the owner's place.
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
	public let plan: WirePlan?
	public let footer: WireStyled?
	public let buttons: [[WireButton]]?
	public let question: WireQuestion?
	/// The answer the agent took, on its receipt.
	public let answered: WireAnswered?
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
	public let edited: Int64?
	/// What an owner voice note said, once transcribed and submitted.
	public let transcript: String?
	/// The owner interrupted the agent's turn from the app after this message, the chat's newest then.
	public let interrupted: Bool?
	/// Read back from the agent's transcript: never unread, and a live copy wins.
	public let history: Bool?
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
	/// reply: what `muxscope://conversation/HASH/reply/ANCHOR` names.
	public let anchor: String?
	/// The `muxscope://conversation/…` links in the text, in order and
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

	public init(id: String, topic: String?, from: WireSender, ts: Int64, kind: WireKind, text: String, format: WireTextFormat, bold: [[UInt32]]?, responses: [String]?, thinking: [UInt32]?, plan: WirePlan?, footer: WireStyled?, buttons: [[WireButton]]?, question: WireQuestion?, answered: WireAnswered?, reply_prompt: Bool?, reply_to: String?, blobs: [WireBlobRef]?, client_id: String?, outcome: WireOutcome?, reason: String?, receipt: WireReceipt?, edited: Int64?, transcript: String?, interrupted: Bool?, history: Bool?, links: [String]?, same: [String]?, alert: WireAlertSound?, page: String?, timer: WireTimer?, anchor: String?, refs: [WireRef]?, origin: WireOrigin?, rev: UInt64?, marks: [WireMark]?, marked: [WireBlobRef]?, spoken: [WireSpoken]?) {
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
		self.plan = plan
		self.footer = footer
		self.buttons = buttons
		self.question = question
		self.answered = answered
		self.reply_prompt = reply_prompt
		self.reply_to = reply_to
		self.blobs = blobs
		self.client_id = client_id
		self.outcome = outcome
		self.reason = reason
		self.receipt = receipt
		self.edited = edited
		self.transcript = transcript
		self.interrupted = interrupted
		self.history = history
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
	/// The plan and footer stay as they were; otherwise they are as given,
	/// absent being none.
	public let plan_unchanged: Bool?
	public let plan: WirePlan?
	public let footer: WireStyled?
	/// The message's web links and references after the change, in full.
	public let links: [String]?
	public let refs: [WireRef]?
	public let edited: Int64

	public init(topic: String?, id: String, base: UInt64, rev: UInt64, from: UInt32, responses: [String], same: [String], thinking: [UInt32]?, plan_unchanged: Bool?, plan: WirePlan?, footer: WireStyled?, links: [String]?, refs: [WireRef]?, edited: Int64) {
		self.topic = topic
		self.id = id
		self.base = base
		self.rev = rev
		self.from = from
		self.responses = responses
		self.same = same
		self.thinking = thinking
		self.plan_unchanged = plan_unchanged
		self.plan = plan
		self.footer = footer
		self.links = links
		self.refs = refs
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

/// Whether a project machine can be reached (docs/machines.md).
public enum WireMachineState: String, Codable, Equatable, Sendable {
	case running
	/// Its container is stopped: its conversations are exited until resumed.
	case stopped
	/// Its container runs but Muxscope cannot reach it: the state shown is the
	/// last one reported, and the agent takes no input until it is back.
	case unreachable
	/// The container runtime cannot be used.
	case unavailable
}

/// The project machine an agent runs in; absent for the computer's own.
public struct WireAgentMachine: Codable, Equatable, Sendable {
	public let name: String
	public let state: WireMachineState

	public init(name: String, state: WireMachineState) {
		self.name = name
		self.state = state
	}
}

public struct WireGroup: Codable, Equatable, Sendable {
	public let id: String
	public let name: String
	/// A project another person shares: their display name.
	public let shared_by: String?
	/// The project's machine, when it is a container project.
	public let machine: WireAgentMachine?

	public init(id: String, name: String, shared_by: String?, machine: WireAgentMachine?) {
		self.id = id
		self.name = name
		self.shared_by = shared_by
		self.machine = machine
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
	/// The container project shared.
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

/// A person on this computer: an instance, or the admin.
public struct WirePerson: Codable, Equatable, Sendable {
	/// Their name on this computer; what shares name.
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
	case instanceAdd = "instance_add"
	case instanceUpdate = "instance_update"
	case instanceRemove = "instance_remove"
	case projectCreate = "project_create"
	case projectRemove = "project_remove"
	case machineRecreate = "machine_recreate"
}

public enum WireJobState: String, Codable, Equatable, Sendable {
	case running
	case done
	case failed
}

/// A new instance's pairing code, to hand over.
public struct WirePairing: Codable, Equatable, Sendable {
	public let code: String
	/// What the QR code holds.
	public let qr: String
	public let web_url: String
	public let expires_ms: Int64

	public init(code: String, qr: String, web_url: String, expires_ms: Int64) {
		self.code = code
		self.qr = qr
		self.web_url = web_url
		self.expires_ms = expires_ms
	}
}

/// A slow step's job: an instance or a container project being made,
/// updated, or removed.
public struct WireJob: Codable, Equatable, Sendable {
	public let id: String
	public let kind: WireJobKind
	/// The person whose instance it acts in; none for the admin's own
	/// machine, such as an instance being added.
	public let instance: String?
	/// The instance or project it makes or removes.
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
	/// An added person's first pairing code, on their `instance_add` once
	/// done and their Muxscope linked; `pair` makes a new one.
	public let pairing: WirePairing?

	public init(id: String, kind: WireJobKind, instance: String?, target: String, step: String?, steps: [String], labels: [String]?, step_label: String?, state: WireJobState, error: String?, started_ms: Int64, ended_ms: Int64?, pairing: WirePairing?) {
		self.id = id
		self.kind = kind
		self.instance = instance
		self.target = target
		self.step = step
		self.steps = steps
		self.labels = labels
		self.step_label = step_label
		self.state = state
		self.error = error
		self.started_ms = started_ms
		self.ended_ms = ended_ms
		self.pairing = pairing
	}
}

public struct WireInstanceProject: Codable, Equatable, Sendable {
	public let name: String
	public let machine: WireAgentMachine?
	/// Its machine runs on an image an earlier install built: true until it
	/// is recreated, which an update does only for a stopped one.
	public let old_image: Bool?

	public init(name: String, machine: WireAgentMachine?, old_image: Bool?) {
		self.name = name
		self.machine = machine
		self.old_image = old_image
	}
}

/// Where the Tailscale plugin serves an instance: by port, and at its own
/// name once a tailnet admin approved it.
public struct WireInstanceAddress: Codable, Equatable, Sendable {
	/// `answering` (at its name), `waiting` (for approval), `unavailable`
	/// (its name cannot be served), or `off` (by port only).
	public let state: String
	/// `svc:muxscope-NAME`.
	public let service: String?
	/// The address in use.
	public let web_url: String?
	public let port_web_url: String?
	public let service_web_url: String?
	/// A sentence to show as is: the address, or the one step the owner
	/// takes for an approval.
	public let note: String
	/// While it waits: the tailnet policy that approves every current name
	/// at once, to show as code.
	public let policy: String?

	public init(state: String, service: String?, web_url: String?, port_web_url: String?, service_web_url: String?, note: String, policy: String?) {
		self.state = state
		self.service = service
		self.web_url = web_url
		self.port_web_url = port_web_url
		self.service_web_url = service_web_url
		self.note = note
		self.policy = policy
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

/// What a provider serves: `project_source` (New project lists its items,
/// `label`), `git_host` (`hosts`), or a kind a newer client knows.
public struct WireProviderOffer: Codable, Equatable, Sendable {
	public let kind: String
	public let label: String?
	public let hosts: [String]?

	public init(kind: String, label: String?, hosts: [String]?) {
		self.kind = kind
		self.label = label
		self.hosts = hosts
	}
}

/// One row beneath a provider: grouped by `subtitle`, with a switch from
/// `share`/`unshare` and "Share with everyone" from `share_all`/`unshare_all`
/// (locked on while `everyone`). Clients skip actions they do not know and
/// show an unknown `status` as its `detail`. With `reload`, turning it on asks
/// whether to reload the person's running conversations now.
public struct WireProviderEntry: Codable, Equatable, Sendable {
	public let id: String
	public let title: String
	public let subtitle: String?
	/// `shared`, `off`, `unavailable`, `own` (theirs wins), or one a newer client knows.
	public let status: String
	public let detail: String?
	public let everyone: Bool?
	public let reload: Bool?
	public let actions: [String]

	public init(id: String, title: String, subtitle: String?, status: String, detail: String?, everyone: Bool?, reload: Bool?, actions: [String]) {
		self.id = id
		self.title = title
		self.subtitle = subtitle
		self.status = status
		self.detail = detail
		self.everyone = everyone
		self.reload = reload
		self.actions = actions
	}
}

/// Something a person can connect or is given (docs/app-protocol.md,
/// "Providers"), rendered from this data alone. Clients skip offer kinds,
/// actions, and flow kinds they do not know, and show an unknown status as
/// its `detail`.
public struct WireProvider: Codable, Equatable, Sendable {
	public let id: String
	public let name: String
	public let description: String?
	public let icon: WireProviderIcon
	/// `own`: this person connects it; `admin`: the admin gives it.
	public let origin: String
	public let state: WireProviderState
	/// What a device may do now: `connect`, `disconnect`, `cancel`, `submit`,
	/// `share`, `unshare`, or ones a newer client knows.
	public let actions: [String]
	public let offers: [WireProviderOffer]
	/// Rows beneath it, such as each skill and MCP server the admin may share.
	public let items: [WireProviderEntry]?
	/// Turning it off (`unshare`) asks first, with this sentence.
	public let confirm_off: String?

	public init(id: String, name: String, description: String?, icon: WireProviderIcon, origin: String, state: WireProviderState, actions: [String], offers: [WireProviderOffer], items: [WireProviderEntry]?, confirm_off: String?) {
		self.id = id
		self.name = name
		self.description = description
		self.icon = icon
		self.origin = origin
		self.state = state
		self.actions = actions
		self.offers = offers
		self.items = items
		self.confirm_off = confirm_off
	}
}

/// One person, as the admin's People screen lists it.
public struct WireInstance: Codable, Equatable, Sendable {
	public let name: String
	public let display_name: String
	public let port: UInt16
	/// Their web client's address.
	public let web_url: String
	/// `ready`, `incomplete: STEP`, or `removing: STEP`.
	public let state: String
	public let worker_running: Bool
	public let endpoint_up: Bool
	/// Their installed Muxscope matches the admin's.
	public let current: Bool
	public let link: WirePeerState
	/// Their projects' names and machines; never their chats.
	public let projects: [WireInstanceProject]
	/// Their tailnet address, while the Tailscale plugin serves it.
	public let address: WireInstanceAddress?
	/// What the admin gives them (`origin: "admin"`, each with its switch,
	/// `share` or `unshare`), then their own providers' state, as their
	/// worker last said (`origin: "own"`, no actions).
	public let providers: [WireProvider]

	public init(name: String, display_name: String, port: UInt16, web_url: String, state: String, worker_running: Bool, endpoint_up: Bool, current: Bool, link: WirePeerState, projects: [WireInstanceProject], address: WireInstanceAddress?, providers: [WireProvider]) {
		self.name = name
		self.display_name = display_name
		self.port = port
		self.web_url = web_url
		self.state = state
		self.worker_running = worker_running
		self.endpoint_up = endpoint_up
		self.current = current
		self.link = link
		self.projects = projects
		self.address = address
		self.providers = providers
	}
}

/// The People `instances` answer: each person's instance, and the picker of
/// what the admin shares with their own container projects (`name: "_machines"`).
public struct WireInstancesResult: Codable, Equatable, Sendable {
	public let instances: [WireInstance]
	public let machines_shared: WireProvider?

	public init(instances: [WireInstance], machines_shared: WireProvider?) {
		self.instances = instances
		self.machines_shared = machines_shared
	}
}

/// `providers` → `list`, and the `providers` event.
public struct WireProviders: Codable, Equatable, Sendable {
	public let version: UInt32
	public let providers: [WireProvider]

	public init(version: UInt32, providers: [WireProvider]) {
		self.version = version
		self.providers = providers
	}
}

/// One item of a project source, from `call` with action `list`.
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

public enum WireContainerState: String, Codable, Equatable, Sendable {
	case running
	case stopped
	case unreachable
	case unavailable
	/// Listed, not made yet (a job may be making it).
	case absent
}

/// How a container project began.
public enum WireContainerOrigin: String, Codable, Equatable, Sendable {
	case existing
	case new
	case clone
}

/// A container project (`projects` `list`).
public struct WireContainerProject: Codable, Equatable, Sendable {
	public let name: String
	public let state: WireContainerState
	/// The person's checkout it was cloned from.
	public let repo: String
	public let origin: WireContainerOrigin
	/// It runs the image the person's Muxscope builds now.
	public let image_current: Bool
	public let memory: String
	/// Live agents in it.
	public let agents: UInt32
	/// Its branches not yet fetched into `repo`.
	public let unfetched: [String]?
	public let shares: [WireShareTo]?
	public let error: String?

	public init(name: String, state: WireContainerState, repo: String, origin: WireContainerOrigin, image_current: Bool, memory: String, agents: UInt32, unfetched: [String]?, shares: [WireShareTo]?, error: String?) {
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
	}
}

public enum WireProxyPlugin: String, Codable, Equatable, Sendable {
	case running
	/// `[plugins.claude-proxy]` is off, or the plugin is restarting.
	case unavailable
}

public enum WireRefreshState: String, Codable, Equatable, Sendable {
	case ok
	case running
	/// The admin needs to `/login` in their own Claude.
	case failed
}

public struct WireLoginSource: Codable, Equatable, Sendable {
	/// The admin's login is there.
	public let present: Bool
	/// When its access token expires; Claude refreshes it.
	public let expires_ms: Int64?
	/// When the proxy last ran the admin's `claude auth status` to refresh it.
	public let refreshed_ms: Int64?
	public let refresh: WireRefreshState?

	public init(present: Bool, expires_ms: Int64?, refreshed_ms: Int64?, refresh: WireRefreshState?) {
		self.present = present
		self.expires_ms = expires_ms
		self.refreshed_ms = refreshed_ms
		self.refresh = refresh
	}
}

public enum WireLoginTargetKind: String, Codable, Equatable, Sendable {
	case machine
	case instance
}

public enum WireLoginTargetState: String, Codable, Equatable, Sendable {
	/// Its socket is not made yet.
	case waiting
	case ready
	/// Used in the last two minutes.
	case active
	/// A connection from another user was refused in the last hour.
	case refused
	case error
}

/// A machine, or an instance's host Claude, served on a socket of its own.
public struct WireLoginTarget: Codable, Equatable, Sendable {
	/// `machine:NAME`, `instance:NAME`, or `instance:NAME/machine:NAME`.
	public let id: String
	public let kind: WireLoginTargetKind
	public let instance: String?
	public let machine: String?
	public let state: WireLoginTargetState
	public let last_used_ms: Int64?
	/// Since the proxy started.
	public let requests: Int64
	public let input_tokens: Int64
	public let output_tokens: Int64
	/// Why it is `error`.
	public let error: String?

	public init(id: String, kind: WireLoginTargetKind, instance: String?, machine: String?, state: WireLoginTargetState, last_used_ms: Int64?, requests: Int64, input_tokens: Int64, output_tokens: Int64, error: String?) {
		self.id = id
		self.kind = kind
		self.instance = instance
		self.machine = machine
		self.state = state
		self.last_used_ms = last_used_ms
		self.requests = requests
		self.input_tokens = input_tokens
		self.output_tokens = output_tokens
		self.error = error
	}
}

/// The admin's Claude proxy (`claude_login`, CONTRACT-proxy.md): the login's
/// expiry and each target's state and use, never a token.
public struct WireClaudeLogin: Codable, Equatable, Sendable {
	public let plugin: WireProxyPlugin
	/// The admin's login as the proxy reads it; `None` while it is not running.
	public let source: WireLoginSource?
	public let targets: [WireLoginTarget]

	public init(plugin: WireProxyPlugin, source: WireLoginSource?, targets: [WireLoginTarget]) {
		self.plugin = plugin
		self.source = source
		self.targets = targets
	}
}

/// The `muxscope.toml` that declares an agent: always running, paused by a
/// stop, failed after a crash loop until the owner starts it.
public struct WireDeclared: Codable, Equatable, Sendable {
	/// The project folder.
	public let folder: String
	/// Its id in the file.
	public let id: String
	public let paused: Bool
	/// Why it failed: `crash_loop` or `start_uncertain`.
	public let failed: String?

	public init(folder: String, id: String, paused: Bool, failed: String?) {
		self.folder = folder
		self.id = id
		self.paused = paused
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

/// A project's `muxscope.toml`, as `project_files` lists it.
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

/// What an agent is doing, from the router's leading status symbol.
public enum WireTopicState: String, Codable, Equatable, Sendable {
	case approval
	case question
	case running
	case idle
	/// Started, and its provider has yet to report anything.
	case starting
	case unknown
	case exited
}

/// A chat's picture: exactly one of an emoji or an image.
public struct WireAvatar: Codable, Equatable, Sendable {
	public let emoji: String?
	/// A blob ID `fetch` returns: a square JPEG, PNG, or WebP.
	public let image: String?

	public init(emoji: String?, image: String?) {
		self.emoji = emoji
		self.image = image
	}
}

/// One tool call, as Claude Code shows it: `⏺ Bash(cargo test)`.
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
	/// When auto-delete will remove this stopped conversation; absent while
	/// it is live, kept, otherwise exempt, or auto-delete is off.
	public let deletes_ms: Int64?
	/// The project machine the agent runs in; absent for the computer's own.
	public let machine: WireAgentMachine?
	/// The project file that declares the agent; absent for any other.
	public let declared: WireDeclared?
	/// Another person shares this chat; absent for one's own.
	public let shared: WireSharedFrom?
	/// Who this chat is shared with.
	public let shares: [WireShareTo]?

	public init(id: String, title: String, state: WireTopicState, group: String?, master: Bool, manager: Bool, managers: [String]?, read: String, created_ms: Int64, avatar: WireAvatar?, tools: [WireToolCall]?, pins: [WirePin]?, muted: Bool, kept: Bool, ephemeral: Bool, reload_pending: Bool, deletes_ms: Int64?, machine: WireAgentMachine?, declared: WireDeclared?, shared: WireSharedFrom?, shares: [WireShareTo]?) {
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
		self.pins = pins
		self.muted = muted
		self.kept = kept
		self.ephemeral = ephemeral
		self.reload_pending = reload_pending
		self.deletes_ms = deletes_ms
		self.machine = machine
		self.declared = declared
		self.shared = shared
		self.shares = shares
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
	/// This device's person is the admin: it manages instances (People).
	public let admin: Bool?
	/// The providers layer's version (Settings → Connections, project
	/// sources); absent from a server without it.
	public let providers: UInt32?
	/// The project the Master runs in: the apps list it as no project, as the
	/// Master's own row stands for it. Absent without a Master.
	public let master_project: String?

	public init(personal_hub: Bool, narration: Bool, narration_rewrite: Bool, transcription: Bool?, voice_max_seconds: UInt32, web_push_key: String?, admin: Bool?, providers: UInt32?, master_project: String?) {
		self.personal_hub = personal_hub
		self.narration = narration
		self.narration_rewrite = narration_rewrite
		self.transcription = transcription
		self.voice_max_seconds = voice_max_seconds
		self.web_push_key = web_push_key
		self.admin = admin
		self.providers = providers
		self.master_project = master_project
	}
}

/// The full state, sent when a device cannot resume from its cursor.
public struct WireSnapshot: Codable, Equatable, Sendable {
	public let epoch: String
	public let seq: UInt64
	public let device: String
	public let features: WireFeatures
	public let groups: [WireGroup]
	public let topics: [WireTopic]
	public let messages: [WireMessage]
	public let root_read: String
	public let queues: [WireQueue]

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures, groups: [WireGroup], topics: [WireTopic], messages: [WireMessage], root_read: String, queues: [WireQueue]) {
		self.epoch = epoch
		self.seq = seq
		self.device = device
		self.features = features
		self.groups = groups
		self.topics = topics
		self.messages = messages
		self.root_read = root_read
		self.queues = queues
	}
}

/// A resumed connection; missed events follow.
public struct WireWelcome: Codable, Equatable, Sendable {
	public let epoch: String
	public let seq: UInt64
	public let device: String
	public let features: WireFeatures

	public init(epoch: String, seq: UInt64, device: String, features: WireFeatures) {
		self.epoch = epoch
		self.seq = seq
		self.device = device
		self.features = features
	}
}

/// A conversation from Muxscope's activity history.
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
	/// Muxscope's identity for the conversation, which notification links hash.
	public let conversation_key: String
	/// The owner keeps the conversation: auto-delete never removes it.
	public let kept: Bool
	/// It goes once idle for the server's `ephemeral_after_ms`; its
	/// `deletes_ms`, live or stopped, is when, while it stays idle.
	public let ephemeral: Bool
	/// When auto-delete will remove this stopped conversation.
	public let deletes_ms: Int64?
	/// The project machine the agent runs in; absent for the computer's own.
	public let machine: WireAgentMachine?
	/// The project file that declares the agent.
	public let declared: WireDeclared?
	/// Another person shares this conversation.
	public let shared: WireSharedFrom?

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, updated_ms: Int64, topic: String?, conversation_key: String, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, machine: WireAgentMachine?, declared: WireDeclared?, shared: WireSharedFrom?) {
		self.id = id
		self.title = title
		self.provider = provider
		self.project = project
		self.state = state
		self.updated_ms = updated_ms
		self.topic = topic
		self.conversation_key = conversation_key
		self.kept = kept
		self.ephemeral = ephemeral
		self.deletes_ms = deletes_ms
		self.machine = machine
		self.declared = declared
		self.shared = shared
	}
}

/// A project a new agent can start in. `projects` lists them most recently
/// used first, as the chooser ranks them.
public struct WireProject: Codable, Equatable, Sendable {
	public let name: String
	public let cwd: String

	public init(name: String, cwd: String) {
		self.name = name
		self.cwd = cwd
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

/// What a new agent of one provider can run with: suggested models (any
/// other may be typed), its efforts lowest first (none for OpenCode), and
/// what the agents a manager creates run with unless it names its own.
public struct WireLaunchProvider: Codable, Equatable, Sendable {
	public let provider: String
	public let models: [String]
	public let efforts: [String]
	public let team: WireLaunchChoice

	public init(provider: String, models: [String], efforts: [String], team: WireLaunchChoice) {
		self.provider = provider
		self.models = models
		self.efforts = efforts
		self.team = team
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

/// `agents create`'s reply, as far as clients read it.
public struct WireCreatedAgent: Codable, Equatable, Sendable {
	/// Present once the agent's conversation is known.
	public let conversation_key: String?
	/// The new agent's chat, when it already exists; else find it by
	/// `conversation_key` once it appears.
	public let topic: String?
	public let ephemeral: Bool?
	/// The first message was sent; absent when there was none.
	public let prompted: Bool?
	/// Why the first message was not sent; the agent runs either way.
	public let prompt_error: String?

	public init(conversation_key: String?, topic: String?, ephemeral: Bool?, prompted: Bool?, prompt_error: String?) {
		self.conversation_key = conversation_key
		self.topic = topic
		self.ephemeral = ephemeral
		self.prompted = prompted
		self.prompt_error = prompt_error
	}
}

/// `agents options`: the provider preselected for a new agent, and each
/// launchable provider's choices.
public struct WireLaunchOptions: Codable, Equatable, Sendable {
	public let default_provider: String
	/// How long an ephemeral conversation stays idle before it goes.
	public let ephemeral_after_ms: Int64
	public let providers: [WireLaunchProvider]

	public init(default_provider: String, ephemeral_after_ms: Int64, providers: [WireLaunchProvider]) {
		self.default_provider = default_provider
		self.ephemeral_after_ms = ephemeral_after_ms
		self.providers = providers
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
	/// The project machine the agent runs in; absent for the computer's own.
	public let machine: WireAgentMachine?
	/// The project file that declares the agent.
	public let declared: WireDeclared?
	/// Another person shares this conversation.
	public let shared: WireSharedFrom?
	/// A live agent's newest prompts, replies, and in-between text, oldest
	/// first, when it has a transcript.
	public let peek: [WireOverviewMessage]?

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, detail: String, updated_ms: Int64, topic: String?, conversation_key: String, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, machine: WireAgentMachine?, declared: WireDeclared?, shared: WireSharedFrom?, peek: [WireOverviewMessage]?) {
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
		self.machine = machine
		self.declared = declared
		self.shared = shared
		self.peek = peek
	}
}

public struct WireOverviewProject: Codable, Equatable, Sendable {
	public let name: String
	public let attention: UInt32
	public let running: UInt32
	public let ready: UInt32
	/// Another person's project shared with the owner: their name, apart
	/// from a project of the owner's own of the same name.
	public let person: String?
	/// That person's display name.
	public let shared_by: String?

	public init(name: String, attention: UInt32, running: UInt32, ready: UInt32, person: String?, shared_by: String?) {
		self.name = name
		self.attention = attention
		self.running = running
		self.ready = ready
		self.person = person
		self.shared_by = shared_by
	}
}

/// Why a schedule needs attention.
public enum WireScheduleProblem: String, Codable, Equatable, Sendable {
	case failed
	case uncertain
	case recovery
}

public struct WireOverviewSchedule: Codable, Equatable, Sendable {
	public let id: String
	public let provider: String
	public let project: String
	/// The prompt's first line.
	public let prompt: String
	/// A personal hub reminder.
	public let reminder: Bool
	/// From a project's `muxscope.toml`: read-only but for pause and run now.
	public let file: Bool?
	public let next_ms: Int64?
	public let problem: WireScheduleProblem?
	public let at_ms: Int64?

	public init(id: String, provider: String, project: String, prompt: String, reminder: Bool, file: Bool?, next_ms: Int64?, problem: WireScheduleProblem?, at_ms: Int64?) {
		self.id = id
		self.provider = provider
		self.project = project
		self.prompt = prompt
		self.reminder = reminder
		self.file = file
		self.next_ms = next_ms
		self.problem = problem
		self.at_ms = at_ms
	}
}

public struct WireOverviewSchedules: Codable, Equatable, Sendable {
	public let available: Bool
	public let worker_running: Bool
	/// Paused schedules, which never appear among the next runs.
	public let paused: UInt32
	/// The soonest first.
	public let next: [WireOverviewSchedule]
	public let problems: [WireOverviewSchedule]

	public init(available: Bool, worker_running: Bool, paused: UInt32, next: [WireOverviewSchedule], problems: [WireOverviewSchedule]) {
		self.available = available
		self.worker_running = worker_running
		self.paused = paused
		self.next = next
		self.problems = problems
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

public struct WireOverviewTasks: Codable, Equatable, Sendable {
	/// Off or unreadable: no items, never a partial list.
	public let available: Bool
	public let timezone: String
	/// Captures still waiting for the Master.
	public let pending: UInt32
	/// Overdue, due, or starting by the end of today; overdue first.
	public let items: [WireOverviewTask]

	public init(available: Bool, timezone: String, pending: UInt32, items: [WireOverviewTask]) {
		self.available = available
		self.timezone = timezone
		self.pending = pending
		self.items = items
	}
}

/// The dashboard: agents by what they need, conversations that ended in the
/// last day, the next scheduled runs, and today's personal tasks.
public struct WireOverview: Codable, Equatable, Sendable {
	public let as_of_ms: Int64
	/// A question or an approval, the longest waiting first.
	public let attention: [WireOverviewAgent]
	/// The most recent first.
	public let running: [WireOverviewAgent]
	/// Waiting for a prompt, the most recent first.
	public let ready: [WireOverviewAgent]
	/// Exited in the last day, the newest first.
	public let ended: [WireOverviewAgent]
	public let projects: [WireOverviewProject]
	public let schedules: WireOverviewSchedules
	public let tasks: WireOverviewTasks
	/// Project files waiting for trust or invalid.
	public let project_files: [WireProjectFile]?

	public init(as_of_ms: Int64, attention: [WireOverviewAgent], running: [WireOverviewAgent], ready: [WireOverviewAgent], ended: [WireOverviewAgent], projects: [WireOverviewProject], schedules: WireOverviewSchedules, tasks: WireOverviewTasks, project_files: [WireProjectFile]?) {
		self.as_of_ms = as_of_ms
		self.attention = attention
		self.running = running
		self.ready = ready
		self.ended = ended
		self.projects = projects
		self.schedules = schedules
		self.tasks = tasks
		self.project_files = project_files
	}
}

public struct WireCanvasWindow: Codable, Equatable, Sendable {
	/// What `canvas_move` takes: the conversation, or the process before
	/// its provider names one.
	public let key: String
	public let title: String
	public let provider: String
	public let project: String
	public let state: WireTopicState
	public let detail: String
	public let updated_ms: Int64
	/// Its app chat, when it has one.
	public let topic: String?
	public let conversation_key: String
	/// The `key` of the window whose agent launched this one, or of the
	/// note for the schedule that did.
	public let parent: String?
	public let x: Int32
	public let y: Int32
	public let w: UInt32
	public let h: UInt32
	/// It runs in a terminal whose screen `screens` sends; otherwise show
	/// its `peek`.
	public let terminal: Bool
	/// An ended conversation: one that started a live window, or any, when
	/// the client asked for them.
	public let exited: Bool?
	/// The owner keeps the conversation: auto-delete never removes it.
	public let kept: Bool
	/// It goes once idle for the server's `ephemeral_after_ms`; its
	/// `deletes_ms`, live or stopped, is when, while it stays idle.
	public let ephemeral: Bool
	/// When auto-delete will remove this stopped conversation.
	public let deletes_ms: Int64?
	/// The project machine the agent runs in; absent for the computer's own.
	public let machine: WireAgentMachine?
	public let peek: [WireOverviewMessage]?
	/// Another person shares this agent; its frame is their project's.
	public let shared: WireSharedFrom?

	public init(key: String, title: String, provider: String, project: String, state: WireTopicState, detail: String, updated_ms: Int64, topic: String?, conversation_key: String, parent: String?, x: Int32, y: Int32, w: UInt32, h: UInt32, terminal: Bool, exited: Bool?, kept: Bool, ephemeral: Bool, deletes_ms: Int64?, machine: WireAgentMachine?, peek: [WireOverviewMessage]?, shared: WireSharedFrom?) {
		self.key = key
		self.title = title
		self.provider = provider
		self.project = project
		self.state = state
		self.detail = detail
		self.updated_ms = updated_ms
		self.topic = topic
		self.conversation_key = conversation_key
		self.parent = parent
		self.x = x
		self.y = y
		self.w = w
		self.h = h
		self.terminal = terminal
		self.exited = exited
		self.kept = kept
		self.ephemeral = ephemeral
		self.deletes_ms = deletes_ms
		self.machine = machine
		self.peek = peek
		self.shared = shared
	}
}

/// What a project's frame shows: its most urgent window.
public enum WireFrameState: String, Codable, Equatable, Sendable {
	/// A question or an approval.
	case attention
	case running
	case ready
	case unknown
}

/// A project's frame: its windows' bounds, with room for its header.
public struct WireCanvasFrame: Codable, Equatable, Sendable {
	public let project: String
	public let state: WireFrameState
	/// The project's own color, 0 to 11: hue `45 + 30 × color` degrees.
	public let color: UInt32
	/// The project of the frame above it in the board's tree.
	public let parent: String?
	public let x: Int32
	public let y: Int32
	public let w: UInt32
	public let h: UInt32
	/// Another person's project shared with the owner: their name, which
	/// `canvas_color` takes with the project, apart from a same-named one.
	public let person: String?
	/// That person's display name.
	public let shared_by: String?

	public init(project: String, state: WireFrameState, color: UInt32, parent: String?, x: Int32, y: Int32, w: UInt32, h: UInt32, person: String?, shared_by: String?) {
		self.project = project
		self.state = state
		self.color = color
		self.parent = parent
		self.x = x
		self.y = y
		self.w = w
		self.h = h
		self.person = person
		self.shared_by = shared_by
	}
}

public enum WireNoteKind: String, Codable, Equatable, Sendable {
	case schedule
}

/// A note on the board for what started agents: a schedule. It sits in the
/// frame of the agents it started, above them; their `parent` is its `key`.
public struct WireCanvasNote: Codable, Equatable, Sendable {
	public let key: String
	public let kind: WireNoteKind
	/// The schedule's id, which the schedule screens open.
	public let id: String
	public let title: String
	public let detail: String
	public let project: String
	public let x: Int32
	public let y: Int32
	public let w: UInt32
	public let h: UInt32

	public init(key: String, kind: WireNoteKind, id: String, title: String, detail: String, project: String, x: Int32, y: Int32, w: UInt32, h: UInt32) {
		self.key = key
		self.kind = kind
		self.id = id
		self.title = title
		self.detail = detail
		self.project = project
		self.x = x
		self.y = y
		self.w = w
		self.h = h
	}
}

/// A project's own colour, as `canvas_color` set it or the board gave it.
public struct WireCanvasColor: Codable, Equatable, Sendable {
	public let project: String
	/// Another person's shared project: their name, as on its frame.
	public let person: String?
	/// 0 to 11: hue `45 + 30 × color` degrees.
	public let color: UInt32

	public init(project: String, person: String?, color: UInt32) {
		self.project = project
		self.person = person
		self.color = color
	}
}

/// The canvas: every live agent as a window on a board, in one frame per
/// project. Positions and sizes are in terminal cells.
public struct WireCanvas: Codable, Equatable, Sendable {
	public let as_of_ms: Int64
	public let windows: [WireCanvasWindow]
	public let frames: [WireCanvasFrame]
	/// What started windows besides the owner and other agents.
	public let notes: [WireCanvasNote]?
	/// Every project colour the server keeps, frame or not, so lists colour
	/// projects with no live agent.
	public let colors: [WireCanvasColor]?

	public init(as_of_ms: Int64, windows: [WireCanvasWindow], frames: [WireCanvasFrame], notes: [WireCanvasNote]?, colors: [WireCanvasColor]?) {
		self.as_of_ms = as_of_ms
		self.windows = windows
		self.frames = frames
		self.notes = notes
		self.colors = colors
	}
}

public struct WireCanvasMove: Codable, Equatable, Sendable {
	public let key: String
	public let x: Int32
	public let y: Int32

	public init(key: String, x: Int32, y: Int32) {
		self.key = key
		self.x = x
		self.y = y
	}
}

/// A window's height on this client's board, in rows: in Chat view, its
/// title bar and its whole latest exchange at 80 columns.
public struct WireCanvasSize: Codable, Equatable, Sendable {
	public let key: String
	public let h: UInt32

	public init(key: String, h: UInt32) {
		self.key = key
		self.h = h
	}
}

/// Text in one style. A color is `"0"` to `"15"`, the client's terminal
/// palette, or `"#rrggbb"`.
public struct WireScreenRun: Codable, Equatable, Sendable {
	public let t: String
	public let fg: String?
	public let bg: String?
	/// Bold.
	public let b: Bool?
	/// Dim.
	public let d: Bool?
	/// Italic.
	public let i: Bool?
	/// Underlined.
	public let u: Bool?
	/// Inverse: foreground and background swapped.
	public let v: Bool?

	public init(t: String, fg: String?, bg: String?, b: Bool?, d: Bool?, i: Bool?, u: Bool?, v: Bool?) {
		self.t = t
		self.fg = fg
		self.bg = bg
		self.b = b
		self.d = d
		self.i = i
		self.u = u
		self.v = v
	}
}

/// A chat's terminal screen, as `screens` sends it.
public struct WireScreen: Codable, Equatable, Sendable {
	public let topic: String
	/// Changes whenever the screen does.
	public let hash: String?
	public let cols: UInt32?
	public let rows: UInt32?
	/// Absent when `hash` is the one the client sent.
	public let lines: [[WireScreenRun]]?
	/// `no_terminal`, `not_live`, or `error`, when there is no screen.
	public let unavailable: String?

	public init(topic: String, hash: String?, cols: UInt32?, rows: UInt32?, lines: [[WireScreenRun]]?, unavailable: String?) {
		self.topic = topic
		self.hash = hash
		self.cols = cols
		self.rows = rows
		self.lines = lines
		self.unavailable = unavailable
	}
}

/// Why the worker refused a request about a project machine, before
/// anything reached it: `send_failed` and `*_result` carry it as `reason`
/// beside a `message` for people.
public enum WireRefusal: String, Codable, Equatable, Sendable {
	case stopped = "machine_stopped"
	case unreachable = "machine_unreachable"
	case unavailable = "machine_unavailable"
	case unsupported = "machine_unsupported"
	/// Too many calls into the machine at once: nothing reached it.
	case busy = "machine_busy"
	/// The project is not shared with this person.
	case shareNone = "share_none"
	/// Only the sharer does this: stop, delete, and the machine's own.
	case sharerOnly = "sharer_only"
	case shareRevoked = "share_revoked"
	/// The sharer's worker cannot be reached.
	case peerUnreachable = "peer_unreachable"
	/// What shares do not do: teams or schedules across people, and the like.
	case peerUnsupported = "peer_unsupported"
	/// Only container projects and their chats can be shared.
	case notContainer = "not_container"
	/// The folder is not a git repository; `make_git` makes it one.
	case notGit = "not_git"
	/// Only the admin's devices manage instances.
	case adminOnly = "admin_only"
}
