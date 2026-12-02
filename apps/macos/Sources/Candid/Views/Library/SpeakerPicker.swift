import SwiftUI
import CandidLocalization

/// 「这是谁？」: an existing person, a new name, or keep anonymous.
struct SpeakerPicker: View {
    let speaker: MediaLibraryRecord.Speaker
    let people: [SpeakerPerson]
    let choose: (SpeakerChoice) -> Void
    @ViewState private var query = ""
    @FocusState private var focused: Bool

    private var trimmed: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var matches: [SpeakerPerson] {
        trimmed.isEmpty ? Array(people.prefix(8)) : people.filter { $0.name.localizedCaseInsensitiveContains(trimmed) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            SearchField(prompt: L("名字"), text: $query, focus: $focused).onSubmit(submit)
                .padding(.bottom, 4)
            if let name = speaker.name, speaker.status != .confirmed, trimmed.isEmpty {
                option(name, detail: speaker.percent.map { "\($0)%" }, glyph: "person.wave.2") {
                    choose(speaker.voiceId.map { .voice($0, name: name) } ?? .new(name))
                }
            }
            ForEach(matches) { person in
                option(person.name, detail: nil, glyph: "person") { choose(.person(person)) }
            }
            if !trimmed.isEmpty, !people.contains(where: { $0.name == trimmed }) {
                option(L("新建「%@」", trimmed), detail: nil, glyph: "plus") { choose(.new(trimmed)) }
            }
            option(L("保持匿名"), detail: nil, glyph: "minus", secondary: true) { choose(.anonymous) }
            Text(L("确认后，这个说话人最清楚的几段存为样本，只在本机。")).typography(.caption).foregroundStyle(.tertiary)
                .padding(.top, 6).fixedSize(horizontal: false, vertical: true)
        }
        .padding(Space.s).frame(width: 260)
        .onAppear { focused = true }
    }

    private func submit() {
        if let exact = people.first(where: { $0.name == trimmed }) { choose(.person(exact)) }
        else if !trimmed.isEmpty { choose(.new(trimmed)) }
    }

    private func option(_ title: String, detail: String?, glyph: String, secondary: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: Space.xs) {
                Image(systemName: glyph).frame(width: 18).foregroundStyle(.secondary)
                Text(title).typography(.body).foregroundStyle(secondary ? .secondary : .primary).lineLimit(1)
                Spacer()
                if let detail { Text(detail).typography(.caption, digits: true).foregroundStyle(.secondary) }
            }
            .padding(.horizontal, 6).frame(height: 28).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
