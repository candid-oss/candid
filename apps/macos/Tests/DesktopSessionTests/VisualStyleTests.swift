import Testing
@testable import Candid

struct VisualStyleTests {
    @Test func newProfilesUseFlatAndExplicitChoicesWin() {
        #expect(VisualStyle.stored("", legacyMode: nil) == .flat)
        #expect(VisualStyle.stored("unknown", legacyMode: nil) == .flat)
        for style in VisualStyle.allCases {
            #expect(VisualStyle.stored(style.rawValue, legacyMode: "aurora", legacyAmbientTuned: true) == style)
        }
    }

    @Test func legacyBackgroundChoicesSurvive() {
        #expect(VisualStyle.stored("", legacyMode: "plain", legacyAmbientTuned: true) == .flat)
        for customMode in ["app", "aurora", "solid"] {
            #expect(VisualStyle.stored("", legacyMode: customMode) == .ambient)
        }
        #expect(VisualStyle.stored("", legacyMode: nil, legacyAmbientTuned: true) == .ambient)
    }
}
