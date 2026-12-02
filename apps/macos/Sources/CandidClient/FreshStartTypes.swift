import Foundation

// Wire shapes of `POST /local/fresh_start` (docs/specs/fresh-start.md#first-run). The core turns the numbers into
// what the App shows; views never count records themselves.

public struct FreshStartEstimate: Decodable, Sendable, Equatable {
    public let calls: Int
    public let minutes: Int
    public let provider: String?
}

public struct FreshStartStage: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let done: Int
    public let total: Int
}

public struct FreshStartSpent: Decodable, Sendable, Equatable {
    public let calls: Int
    public let cpuMs: Int
    public let elapsedMs: Int

    enum CodingKeys: String, CodingKey { case calls, cpuMs = "cpu_ms", elapsedMs = "elapsed_ms" }
}

public struct FreshStartStatus: Decodable, Sendable, Equatable {
    public enum State: String, Decodable, Sendable { case notStarted = "not_started", running, paused, done }

    public struct Archive: Decodable, Sendable, Equatable {
        public let days: Int
        public let fromMs: Int64

        enum CodingKeys: String, CodingKey { case days, fromMs = "from_ms" }
    }

    public let state: State
    public let freshStart: Archive?
    public let days: Int
    public let fromMs: Int64
    public let daysRead: Int
    public let currentDay: Int?
    public let stages: [FreshStartStage]
    public let modelReady: Bool
    public let dataLayer: Bool
    public let remote: Bool
    public let provider: String?
    public let estimate: FreshStartEstimate
    public let spent: FreshStartSpent
    public let remainingMinutes: Int
    public let waiting: String?

    enum CodingKeys: String, CodingKey {
        case state, days, stages, remote, provider, estimate, spent, waiting
        case freshStart = "fresh_start", fromMs = "from_ms", daysRead = "days_read", currentDay = "current_day"
        case modelReady = "model_ready", dataLayer = "data_layer", remainingMinutes = "remaining_minutes"
    }

    /// The stage being worked on: the first one with work left.
    public var activeStage: FreshStartStage? { stages.first { $0.total > $0.done } }
}

/// What a fresh start would keep and cost (`action: plan`), read from the current library without changing it.
public struct FreshStartPlan: Decodable, Sendable, Equatable {
    public let days: Int
    public let libraryDays: Int
    public let estimate: FreshStartEstimate

    enum CodingKeys: String, CodingKey { case days, estimate, libraryDays = "library_days" }
}
