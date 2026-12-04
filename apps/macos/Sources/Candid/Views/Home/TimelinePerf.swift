/// Home timeline counts read by the performance tests.
enum TimelinePerf {
    enum Counter: String, CaseIterable, Sendable {
        /// Body evaluations of the home page, the stage above the lanes, the lanes, the day header.
        case homeBody, stageBody, scrubberBody, headerBody
        /// Scene builds that ran, and ones whose result equalled the scene already shown.
        case sceneBuild, sceneUnchanged
        /// Image decodes finished by the thumbnail cache.
        case decode
    }

    @MainActor private static var counts: [Counter: Int] = [:]

    @MainActor static func tick(_ counter: Counter) { counts[counter, default: 0] += 1 }
    @MainActor static func count(_ counter: Counter) -> Int { counts[counter] ?? 0 }
    @MainActor static func reset() { counts.removeAll() }
}
