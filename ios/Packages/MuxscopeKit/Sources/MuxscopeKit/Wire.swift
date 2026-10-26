// Generated from plugins/messaging/src/app_wire.rs by its wire_types_are_current test; do not edit.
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

/// An attachment; `fetch` returns its bytes.
public struct WireBlobRef: Codable, Equatable, Sendable {
	public let id: String
	public let mime: String
	public let size: UInt32
	public let width: UInt32?
	public let height: UInt32?
	public let file_name: String?
	/// Seconds of audio.
	public let duration: UInt32?

	public init(id: String, mime: String, size: UInt32, width: UInt32?, height: UInt32?, file_name: String?, duration: UInt32?) {
		self.id = id
		self.mime = mime
		self.size = size
		self.width = width
		self.height = height
		self.file_name = file_name
		self.duration = duration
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

	public init(step: UInt32?, steps: UInt32?, review: Bool, prompt: String, multi: Bool, freeform: Bool, options: [WireQuestionOption], actions: [WireButton], extras: [String], submits_on_pick: Bool) {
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
	case audio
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
	public let plan: WirePlan?
	public let footer: WireStyled?
	public let buttons: [[WireButton]]?
	public let question: WireQuestion?
	/// The agent waits for a typed reply to this message.
	public let reply_prompt: Bool?
	public let reply_to: String?
	public let blobs: [WireBlobRef]?
	public let client_id: String?
	public let outcome: WireOutcome?
	public let edited: Int64?
	/// What an owner voice note said, once transcribed and submitted.
	public let transcript: String?
	/// Read back from the agent's transcript: never unread, and a live copy wins.
	public let history: Bool?
	/// Web links in the text, in order and without repeats.
	public let links: [String]?
	/// Content keys: a history message sharing one with a live message is
	/// the same message.
	public let same: [String]?
	/// What an agent message reads aloud: the prose of its text, or of each
	/// response. Empty when there is nothing to read.
	public let spoken: [String]?

	public init(id: String, topic: String?, from: WireSender, ts: Int64, kind: WireKind, text: String, format: WireTextFormat, bold: [[UInt32]]?, responses: [String]?, plan: WirePlan?, footer: WireStyled?, buttons: [[WireButton]]?, question: WireQuestion?, reply_prompt: Bool?, reply_to: String?, blobs: [WireBlobRef]?, client_id: String?, outcome: WireOutcome?, edited: Int64?, transcript: String?, history: Bool?, links: [String]?, same: [String]?, spoken: [String]?) {
		self.id = id
		self.topic = topic
		self.from = from
		self.ts = ts
		self.kind = kind
		self.text = text
		self.format = format
		self.bold = bold
		self.responses = responses
		self.plan = plan
		self.footer = footer
		self.buttons = buttons
		self.question = question
		self.reply_prompt = reply_prompt
		self.reply_to = reply_to
		self.blobs = blobs
		self.client_id = client_id
		self.outcome = outcome
		self.edited = edited
		self.transcript = transcript
		self.history = history
		self.links = links
		self.same = same
		self.spoken = spoken
	}
}

public struct WireGroup: Codable, Equatable, Sendable {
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
	case idle
	case unknown
	case exited
}

/// An agent chat.
public struct WireTopic: Codable, Equatable, Sendable {
	public let id: String
	/// The agent's name, without status symbols, icons, or the project.
	public let title: String
	public let state: WireTopicState
	public let group: String?
	public let master: Bool
	/// The newest message read on any device.
	public let read: String
	public let created_ms: Int64

	public init(id: String, title: String, state: WireTopicState, group: String?, master: Bool, read: String, created_ms: Int64) {
		self.id = id
		self.title = title
		self.state = state
		self.group = group
		self.master = master
		self.read = read
		self.created_ms = created_ms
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

	public init(personal_hub: Bool, narration: Bool, narration_rewrite: Bool) {
		self.personal_hub = personal_hub
		self.narration = narration
		self.narration_rewrite = narration_rewrite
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

	public init(id: String, title: String, provider: String, project: String, state: WireTopicState, updated_ms: Int64, topic: String?, conversation_key: String) {
		self.id = id
		self.title = title
		self.provider = provider
		self.project = project
		self.state = state
		self.updated_ms = updated_ms
		self.topic = topic
		self.conversation_key = conversation_key
	}
}

/// A project a new agent can start in.
public struct WireProject: Codable, Equatable, Sendable {
	public let name: String
	public let cwd: String

	public init(name: String, cwd: String) {
		self.name = name
		self.cwd = cwd
	}
}
