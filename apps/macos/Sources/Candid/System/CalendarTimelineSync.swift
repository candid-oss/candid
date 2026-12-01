import AppKit
import CandidClient
import CandidLocalization
import EventKit
import Foundation
import SwiftUI
import TimelineConnectors

/// The App owns EventKit access. This coordinator schedules a single import at a time.
@MainActor final class CalendarTimelineSync {
    static let shared = CalendarTimelineSync()
    static let consentKey = "calendar.timelineSync.enabled"

    static var available: Bool {
        !AIRuntime.isTesting && !TimelineService.isolated(isDemo: ProcessInfo.processInfo.arguments.contains("--mock"))
            && !ProcessInfo.processInfo.arguments.contains("--qa-floating-dir")
    }

    private lazy var importer = CalendarTimelineImporter(source: EventKitDataSource())
    private var channel: LocalChannel?
    private var observers: [NSObjectProtocol] = []
    private var lastAuthorization: [EKAuthorizationStatus] = []
    private var task: Task<Void, Never>?
    /// nil when no trigger is pending, true when the user requested an immediate sync.
    private var pending: Bool?
    private var waitingForPower = false

    func start(channel: LocalChannel) {
        self.channel = channel
        if observers.isEmpty {
            let notifications = NotificationCenter.default
            observers = [Notification.Name.EKEventStoreChanged, .NSCalendarDayChanged].map { name in
                notifications.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                    MainActor.assumeIsolated { self?.request() }
                }
            }
            observers.append(notifications.addObserver(forName: NSApplication.didBecomeActiveNotification,
                                                       object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.authorizationChanged() }
            })
            observers.append(notifications.addObserver(forName: BackgroundPower.changed, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    if let self, self.waitingForPower || self.task != nil { self.request() }
                }
            })
        }
        if Self.enabled { lastAuthorization = Self.authorization }
        request()
    }

    func stop() {
        channel = nil
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers.removeAll()
        cancelPending()
    }

    func consentChanged(enabled: Bool) {
        if enabled {
            lastAuthorization = Self.authorization
            request()
        } else {
            lastAuthorization = []
            cancelPending()
        }
    }

    func request(manual: Bool = false) {
        guard channel != nil, Self.enabled else { return }
        pending = manual || pending == true
        launchPending()
    }

    private static var enabled: Bool { UserDefaults.standard.bool(forKey: consentKey) }
    private static var authorization: [EKAuthorizationStatus] {
        [EKEventStore.authorizationStatus(for: .event), EKEventStore.authorizationStatus(for: .reminder)]
    }

    private func authorizationChanged() {
        guard Self.enabled else { return }
        let statuses = Self.authorization
        guard lastAuthorization != statuses else { return }
        lastAuthorization = statuses
        request()
    }

    private func cancelPending() {
        pending = nil
        waitingForPower = false
        task?.cancel()
    }

    private func launchPending() {
        guard task == nil, let channel, let manual = pending else { return }
        pending = nil
        let excluded = UserDefaults.standard.stringArray(forKey: "ai.agenda.excludedCalendars") ?? []
        let importer = self.importer
        task = Task(priority: .utility) { [weak self] in
            let waiting = await importer.sync(on: channel, excluding: excluded, manual: manual)
            guard let self else { return }
            if !Task.isCancelled { self.waitingForPower = waiting }
            self.task = nil
            self.launchPending()
        }
    }
}

struct CalendarTimelineSyncToggle: View {
    @AppStorage(CalendarTimelineSync.consentKey) private var enabled = false

    var body: some View {
        Toggle(L("将日历与提醒事项存入时间线"), isOn: Binding(get: { enabled }, set: { value in
            enabled = value
            CalendarTimelineSync.shared.consentChanged(enabled: value)
        }))
        .disabled(!CalendarTimelineSync.available)
    }
}
