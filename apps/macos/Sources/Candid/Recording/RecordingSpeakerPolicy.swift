import Foundation

struct RecordingSpeakerPolicy: Codable, Equatable {
    var version = 1
    var preset = "balanced"
    var maxSpeakers = 0
}
