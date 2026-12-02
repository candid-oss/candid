import Foundation

// App-side decoding for docs/plans/respec-seams.md#read. Keep wire shapes here so
// views and their synthetic scenarios use the same decoding path.

public enum ContextBackfillPhase: String, Decodable, Sendable {
    case notStarted = "not_started"
    case processingRecent = "processing_recent"
    case preliminary, backfilling, complete
}

public struct ContextSourceProgress: Decodable, Identifiable, Sendable {
    public let source: String
    public let processed: Int
    public let total: Int?
    public let phase: String
    public let reason: String?
    public let needsUserAction: Bool
    public var id: String { "\(source):\(phase)" }
}

public struct ContextColdStart: Decodable, Sendable {
    public let state: ContextBackfillPhase
    public let sources: [ContextSourceProgress]
}

public enum ContextAudience: String, Codable, CaseIterable, Sendable {
    case onlyMe = "self"
    case localAI = "local_ai"
    case external
}

public enum ContextOwner: String, Codable, Sendable {
    case me = "self"
    case other
}

public enum ContextLoopState: String, Codable, Sendable {
    case open, expired
    case completed = "done"
    case abandoned = "cancelled"
}

public struct ContextRef: Decodable, Hashable, Sendable {
    public struct Span: Decodable, Hashable, Sendable {
        public let start: Int
        public let end: Int
        public let unit: String?
        public let field: String?
        public let chunkOrd: Int?
    }

    public let id: String
    public let kind: String
    public let revision: Int
    public let revisionFingerprint: String?
    public let span: Span?

    public init(id: String, kind: String, revision: Int, revisionFingerprint: String? = nil, span: Span? = nil) {
        self.id = id
        self.kind = kind
        self.revision = revision
        self.revisionFingerprint = revisionFingerprint
        self.span = span
    }
}

public struct ContextReferenceResult: Decodable, Sendable {
    public enum Status: String, Decodable, Sendable { case available, unavailable }
    public let status: Status
    public let reason: String?
    public let source: String?
    public let time: Int64?
    public let title: String?
    public let excerpt: String?
    public let refs: [ContextRef]?
}

public struct ContextLoop: Decodable, Identifiable, Sendable {
    public let id: String
    public let owner: ContextOwner
    public let counterpart: String?
    public let what: String
    public let since: Int64?
    public let due: Int64?
    public let state: ContextLoopState
    public let refs: [ContextRef]
}

public struct ContextBlock: Decodable, Identifiable, Sendable {
    public let id: String
    public let start: Int64
    public let end: Int64
    public let main: String?
    public let refs: [ContextRef]
    /// Source kinds in the block (`screen`, `mail`, …) and the total number of cited records; older cores omit them.
    public let sources: [String]?
    public let refCount: Int?
    /// For a block organizing has not named: its main window (「Ghostty · release-recovery」). App only.
    public let label: String?
    /// Screen time per app inside the block, longest first. App only.
    public let apps: [ContextAppTime]?
}

/// One block on the timeline (`day_timeline`). `read` is false until organizing has read it; then `title` and
/// `main` name it. `label` (main window) and `apps` come from what was on screen, with or without organizing.
public struct ContextTimelineBlock: Decodable, Identifiable, Hashable, Sendable {
    public struct Output: Decodable, Hashable, Sendable {
        public let kind: String
        public let statement: String
    }
    public struct Side: Decodable, Hashable, Sendable {
        public let topic: String
        public let count: Int
    }
    public let id: String
    public let revision: Int
    public let start: Int64
    public let end: Int64
    public let read: Bool
    public let title: String?
    public let main: String?
    public let steps: [String]
    public let outputs: [Output]
    public let pending: [String]
    public let side: [Side]
    public let label: String?
    public let apps: [ContextAppTime]?

    public init(id: String, revision: Int = 1, start: Int64, end: Int64, read: Bool, title: String?, main: String?,
                steps: [String] = [], outputs: [Output] = [], pending: [String] = [], side: [Side] = [],
                label: String? = nil, apps: [ContextAppTime]? = nil) {
        self.id = id; self.revision = revision; self.start = start; self.end = end; self.read = read
        self.title = title; self.main = main; self.steps = steps; self.outputs = outputs; self.pending = pending
        self.side = side; self.label = label; self.apps = apps
    }
}

public struct ContextTimelinePage: Decodable, Sendable {
    public let date: String
    public let items: [ContextTimelineBlock]
    public let nextCursor: String?
    /// End of the latest block organizing has read on this date (ms), for 「整理到 16:40」.
    public let organizedUntil: Int64?

    public init(date: String, items: [ContextTimelineBlock], nextCursor: String? = nil, organizedUntil: Int64? = nil) {
        self.date = date; self.items = items; self.nextCursor = nextCursor; self.organizedUntil = organizedUntil
    }
}

public struct ContextAppTime: Decodable, Hashable, Sendable {
    public let name: String
    public let seconds: Int

    public init(name: String, seconds: Int) {
        self.name = name
        self.seconds = seconds
    }
}

/// What Today can say without a model (screen time, apps, prompts written, mails received). App only.
public struct ContextGlance: Decodable, Sendable {
    public let screenSeconds: Int
    public let apps: [ContextAppTime]
    public let prompts: Int
    public let mails: Int
}

public enum ContextThreadState: String, Decodable, Sendable {
    case active, stalled, closed
}

public struct ContextThread: Decodable, Identifiable, Sendable {
    public let id: String
    public let title: String
    public let summary: String
    public let detail: String?
    public let state: ContextThreadState?
    public let lastActive: Int64?
    public let blocks: [ContextBlock]?
    public let refs: [ContextRef]
}

public struct ContextNow: Decodable, Sendable {
    public let thread: ContextThread?
    public let loops: [ContextLoop]
    public let gaps: [ContextGap]?
}

/// The menu bar and floating ball at a glance (`status_glance`): how far organizing has got today, the one next thing
/// and the latest block. Already readable; the App only formats the times.
public struct ContextStatusGlance: Decodable, Equatable, Sendable {
    public let organizedUntil: Int64?
    public let next: Next?
    public let latest: Latest?

    public struct Next: Decodable, Equatable, Sendable {
        /// `meeting` (within 30 minutes) or `reply` (someone waiting on you).
        public let kind: String
        public let title: String?
        public let start: Int64?
        public let people: [String]?
        public let who: String?
        public let since: Int64?
        public init(kind: String, title: String?, start: Int64? = nil, people: [String]? = nil, who: String? = nil, since: Int64? = nil) {
            self.kind = kind; self.title = title; self.start = start; self.people = people; self.who = who; self.since = since
        }
    }

    public struct Latest: Decodable, Equatable, Sendable {
        public let start: Int64
        public let end: Int64
        public let title: String?
        public let main: String?
        public let apps: [App]
        public init(start: Int64, end: Int64, title: String?, main: String?, apps: [App]) {
            self.start = start; self.end = end; self.title = title; self.main = main; self.apps = apps
        }
    }

    public struct App: Decodable, Equatable, Sendable {
        public let name: String
        public let bundle: String?
        public init(name: String, bundle: String?) { self.name = name; self.bundle = bundle }
    }

    public init(organizedUntil: Int64?, next: Next?, latest: Latest?) {
        self.organizedUntil = organizedUntil; self.next = next; self.latest = latest
    }
}

public struct ContextSchedule: Decodable, Identifiable, Sendable {
    public let id: String
    public let title: String
    public let start: Int64
    public let end: Int64?
    public let briefing: String?
    public let refs: [ContextRef]
}

public struct ContextChange: Decodable, Identifiable, Sendable {
    public let id: String
    public let summary: String
    public let entries: [String]
    public let canUndo: Bool
}

public struct ContextGap: Decodable, Identifiable, Sendable {
    public let id: String
    public let source: String?
    public let start: Int64
    public let end: Int64?
    public let step: Int
    public let reasonCode: String
    public let filled: Bool
    public let needsUserAction: Bool?
}

public struct ContextToday: Decodable, Sendable {
    public let date: String
    public let now: ContextNow?
    public let waitingOnYou: [ContextLoop]?
    public let waitingOnYouTotal: Int?
    public let nearMeetings: [ContextSchedule]?
    public let schedule: [ContextSchedule]
    public let threads: [ContextThread]
    public let changes: [ContextChange]
    public let gaps: [ContextGap]
    public let review: String?
    public let reviewRefs: [ContextRef]?
    public let activityBlocks: ContextPage<ContextBlock>?
    public let glance: ContextGlance?
}

public struct ContextPage<Item: Decodable & Sendable>: Decodable, Sendable {
    public let items: [Item]
    public let nextCursor: String?
}

public enum ContextEntryStatus: String, Decodable, Sendable {
    case preliminary, stable, stale, corrected
}

public enum ContextEntryLevel: String, Encodable, Sendable {
    case line, paragraph, evidence
}

public struct ContextEntry: Decodable, Identifiable, Sendable {
    public let id: String
    public let question: String
    public let line: String
    public let paragraph: String?
    public let refs: [ContextRef]?
    public let counterexamples: [ContextRef]?
    public let status: ContextEntryStatus
    public let audience: ContextAudience
    public let version: Int
    public let updatedAt: Int64
    public let validFrom: Int64?
    public let validTo: Int64?
    public let confirmedAt: Int64?
    public let method: String?
}

public struct ContextAttention: Decodable, Identifiable, Sendable {
    public struct Option: Decodable, Identifiable, Sendable {
        public let id: String
        public let label: String
    }

    public let id: String
    public let kind: String
    public let text: String
    public let expiresAt: Int64?
    public let needsUserAction: Bool
    public let refs: [ContextRef]
    public let questionVersion: Int?
    public let options: [Option]?
}

public struct ContextCollaborationProfile: Decodable, Equatable, Sendable {
    public let text: String
    public let version: Int
    public let preview: String?
    public let previewKey: String?
}
