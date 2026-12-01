import AppKit
import CandidLocalization
import Carbon
import SwiftUI

/// Carbon hot keys do not need Accessibility or Input Monitoring permission.
@MainActor @Observable final class GlobalHotkeys {
    static let shared = GlobalHotkeys()
    struct Binding: Codable, Equatable {
        var key: UInt32
        var modifiers: UInt32
    }
    private(set) var errors: [String: String] = [:]
    private(set) var bindings: [String: Binding] = [:]
    private(set) var floatingBinding: Binding?
    static let floatingID = "floating"
    private static let floatingHotKeyID: UInt32 = 100
    // Keep the stored key so upgraded installs retain their preference, including an explicit off.
    private static let floatingDefaultsKey = "candid.hotkeys.voice"
    static let floatingKeys: [(title: String, binding: Binding)] = [
        ("⌥ Space", Binding(key: 49, modifiers: UInt32(optionKey))),
        ("⌃⌥ Space", Binding(key: 49, modifiers: UInt32(controlKey | optionKey))),
        ("⇧⌥ Space", Binding(key: 49, modifiers: UInt32(shiftKey | optionKey)))
    ]
    var floatingKeyIndex: Int { floatingBinding.flatMap { binding in Self.floatingKeys.firstIndex { $0.binding == binding } } ?? -1 }
    private var refs: [EventHotKeyRef] = []
    private var handler: EventHandlerRef?
    private var summonFloatingBall: (() -> Void)?
    private let defaults: UserDefaults
    static let keys: [(String, UInt32)] = [("S", 1), ("M", 46), ("R", 15), ("N", 45), ("F", 3), ("J", 38), ("1", 18), ("2", 19), ("3", 20), ("4", 21), ("5", 23)]
    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: "candid.hotkeys"), let values = try? JSONDecoder().decode([String: Binding].self, from: data) { bindings = values }
        // 「帮我写」 is only useful from a shortcut, so it starts with one (⇧⌘J); it can be changed or turned off.
        if !defaults.bool(forKey: "candid.hotkeys.compose.defaulted") {
            defaults.set(true, forKey: "candid.hotkeys.compose.defaulted")
            if bindings[QuickAction.compose.rawValue] == nil, !bindings.values.contains(Binding(key: 38, modifiers: UInt32(cmdKey | shiftKey))) {
                bindings[QuickAction.compose.rawValue] = Binding(key: 38, modifiers: UInt32(cmdKey | shiftKey))
                defaults.set(try? JSONEncoder().encode(bindings), forKey: "candid.hotkeys")
            }
        }
        if defaults.object(forKey: Self.floatingDefaultsKey) == nil {
            floatingBinding = Self.floatingKeys[0].binding
            defaults.set(try? JSONEncoder().encode(floatingBinding), forKey: Self.floatingDefaultsKey)
        } else if let data = defaults.data(forKey: Self.floatingDefaultsKey) {
            floatingBinding = try? JSONDecoder().decode(Binding.self, from: data)
        }
        validate()
    }

    func start(summonFloatingBall: @escaping () -> Void) {
        self.summonFloatingBall = summonFloatingBall
        guard handler == nil else { return }
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var hot = EventHotKeyID()
            guard let event,
                  GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil, MemoryLayout<EventHotKeyID>.size, nil, &hot) == noErr,
                  hot.signature == 0x50564149 else { return OSStatus(eventNotHandledErr) }
            if hot.id == GlobalHotkeys.floatingHotKeyID {
                Task { @MainActor in GlobalHotkeys.shared.summonFloatingBall?() }
                return noErr
            }
            let index = Int(hot.id) - 1
            guard QuickAction.allCases.indices.contains(index) else { return OSStatus(eventNotHandledErr) }
            let action = QuickAction.allCases[index]
            Task { @MainActor in
                if action == .compose { ComposePanel.shared.show() }
                else { NotificationCenter.default.post(name: .candidQuickAction, object: action) }
            }
            return noErr
        }, 1, &spec, nil, &handler)
        register()
    }
    func configure(_ action: QuickAction, key: UInt32?, modifiers: UInt32 = UInt32(cmdKey | shiftKey)) {
        bindings[action.rawValue] = key.map { Binding(key: $0, modifiers: modifiers) }
        defaults.set(try? JSONEncoder().encode(bindings), forKey: "candid.hotkeys")
        if handler != nil { register() } else { validate() }
    }
    func configureFloating(_ binding: Binding?) {
        floatingBinding = binding
        defaults.set(binding.flatMap { try? JSONEncoder().encode($0) } ?? Data(), forKey: Self.floatingDefaultsKey)
        if handler != nil { register() } else { validate() }
    }
    func stop() { refs.forEach { UnregisterEventHotKey($0) }; refs = []; if let handler { RemoveEventHandler(handler) }; handler = nil; summonFloatingBall = nil }
    private func validate() {
        errors = [:]; var used: Set<String> = []
        for action in QuickAction.allCases {
            guard let value = bindings[action.rawValue] else { continue }
            if !used.insert("\(value.key):\(value.modifiers)").inserted { errors[action.rawValue] = L("与另一项快捷键重复") }
        }
        if let floating = floatingBinding, !used.insert("\(floating.key):\(floating.modifiers)").inserted { errors[Self.floatingID] = L("与另一项快捷键重复") }
    }
    private func register() {
        refs.forEach { UnregisterEventHotKey($0) }; refs = []; errors = [:]
        var used: Set<String> = []
        for (index, action) in QuickAction.allCases.enumerated() {
            guard let value = bindings[action.rawValue] else { continue }
            guard used.insert("\(value.key):\(value.modifiers)").inserted else { errors[action.rawValue] = L("与另一项快捷键重复"); continue }
            var ref: EventHotKeyRef?
            let result = RegisterEventHotKey(value.key, value.modifiers, EventHotKeyID(signature: 0x50564149, id: UInt32(index + 1)), GetApplicationEventTarget(), 0, &ref)
            if result == noErr, let ref { refs.append(ref) } else { errors[action.rawValue] = L("快捷键已被占用，请换一个") }
        }
        if let floating = floatingBinding {
            guard used.insert("\(floating.key):\(floating.modifiers)").inserted else { errors[Self.floatingID] = L("与另一项快捷键重复"); return }
            var ref: EventHotKeyRef?
            let result = RegisterEventHotKey(floating.key, floating.modifiers, EventHotKeyID(signature: 0x50564149, id: Self.floatingHotKeyID), GetApplicationEventTarget(), 0, &ref)
            if result == noErr, let ref { refs.append(ref) } else { errors[Self.floatingID] = L("快捷键已被占用，请换一个") }
        }
    }
}

struct HotkeySettingsView: View {
    private let model = GlobalHotkeys.shared
    @AppStorage(FloatingPreferences.voiceKey) private var voice = true
    var body: some View {
        ScrollView { VStack(alignment: .leading, spacing: Space.l) {
            Text(L("快捷操作")).typography(.title)
            FloatingBallShortcutSettings()
            ToggleChip(title: L("悬浮球语音输入"), isOn: $voice)
            ForEach(QuickAction.allCases) { action in
                HStack {
                    Text(action.title).typography(.body)
                    Spacer()
                    if action == .screenshot || action == .marker {
                        SecondaryButton(title: L("运行")) { NotificationCenter.default.post(name: .candidQuickAction, object: action) }
                    }
                    MenuChoice(options: [(UInt32.max, L("关闭"))] + GlobalHotkeys.keys.map { ($0.1, "⇧⌘" + $0.0) },
                               selection: Binding(get: { model.bindings[action.rawValue]?.key ?? UInt32.max }, set: { model.configure(action, key: $0 == UInt32.max ? nil : $0) }))
                }
                if let error = model.errors[action.rawValue] { Text(error).typography(.secondary).foregroundStyle(.red) }
            }
            SettingRow(title: L("截取允许的窗口")) {
                SecondaryButton(title: L("运行")) { NotificationCenter.default.post(name: .candidCaptureAllowedWindow, object: nil) }
            }
            SystemIntegrationSettings().padding(.top, Space.m)
        }.frame(maxWidth: .infinity, alignment: .leading).padding(Space.page) }.scrollIndicators(.hidden)
    }
}

/// Inline controls for the Recording settings page.
struct FloatingBallShortcutSettings: View {
    @AppStorage(FloatingPreferences.ballKey) private var floating = false

    var body: some View {
        SettingRow(title: L("悬浮球")) { ToggleChip(title: L("显示悬浮球"), isOn: $floating) }
        FloatingBallShortcutChoice()
    }
}

struct FloatingBallShortcutChoice: View {
    private let model = GlobalHotkeys.shared

    var body: some View {
        SettingRow(title: L("唤起悬浮球"), detail: model.errors[GlobalHotkeys.floatingID]) {
            MenuChoice(options: [(-1, L("关闭"))] + GlobalHotkeys.floatingKeys.enumerated().map { ($0.offset, $0.element.title) },
                       selection: Binding(get: { model.floatingKeyIndex },
                                          set: { model.configureFloating($0 < 0 ? nil : GlobalHotkeys.floatingKeys[$0].binding) }))
        }
    }
}
