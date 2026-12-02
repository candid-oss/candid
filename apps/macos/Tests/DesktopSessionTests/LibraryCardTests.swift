import Foundation
import Testing
@testable import Candid

/// The library card the core sends (`/local/media {"action":"library"}`, docs/specs/query.md#library) decodes as is.
@Suite struct LibraryCardTests {
    @Test func coreCardDecodes() throws {
        let json = """
        {"items":[{"id":"20000000-0000-4000-8000-000000000001","kind":"recording","title":"定价方案讨论","at":"2026-11-12T05:08:00Z",
          "duration_seconds":2832.0,"meta":null,"transcript":{"state":"done","text":"已转写"},
          "speakers":[{"name":"林舟","named":true,"share":0.41},{"name":"说话人 2","named":false,"share":0.38}],"people":"2 个人",
          "facts_line":"定了 2 件 · 1 件交给你","gist":"专业版 68 元/月",
          "facts":{"decided":[{"text":"专业版 68 元/月","at_seconds":82.0}],
                   "todos":[{"item_id":"it-1","text":"今天下午改定价页文案","yours":true,"done":false,"at_seconds":810.0}],
                   "open":[],"counts":{"decided":2,"todos":1,"yours":1,"open":0}}},
         {"id":"20000000-0000-4000-8000-000000000002","kind":"recording","title":"录音 · 21:15","at":"2026-11-12T13:15:00Z",
          "duration_seconds":null,"meta":null,"transcript":{"state":"needs_model","text":"还没有语音模型","action":"get_model"},
          "speakers":[],"people":null,"facts_line":null,"gist":null,"facts":{"decided":[],"todos":[],"open":[]}}]}
        """
        struct Page: Decodable { let items: [LibraryCard] }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .iso8601
        let cards = try decoder.decode(Page.self, from: Data(json.utf8)).items
        #expect(cards.count == 2)
        #expect(cards[0].factsLine == "定了 2 件 · 1 件交给你")
        #expect(cards[0].facts?.todos.first?.yours == true)
        #expect(cards[0].facts?.decided.first?.atSeconds == 82)
        #expect(cards[0].speakers?.first?.named == true)
        #expect(cards[1].transcript?.action == "get_model")
        #expect(cards[1].facts?.isEmpty == true)
    }
}
