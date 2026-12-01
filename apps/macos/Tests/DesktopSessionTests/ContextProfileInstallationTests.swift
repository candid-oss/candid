import CandidClient
import Foundation
import Testing
@testable import Candid

@Suite struct ContextProfileInstallationTests {
    @Test func installsAndUpdatesOnlyTheSelectedManagedCopy() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent(ContextProfileInstallation.filename)
        let version1 = try profile(version: 1, body: "SYNTHETIC original")
        let version2 = try profile(version: 2, body: "SYNTHETIC changed")
        if case .missing = try ContextProfileInstallation.read(file) {} else { Issue.record("Expected a missing file") }
        try ContextProfileInstallation.install(version1, at: file)
        guard case let .managed(version, text, data) = try ContextProfileInstallation.read(file) else {
            Issue.record("Expected an installed copy")
            return
        }
        #expect(version == 1 && text == version1.text)
        try ContextProfileInstallation.update(version2, at: file, matching: data)
        guard case let .managed(next, updated, newData) = try ContextProfileInstallation.read(file) else {
            Issue.record("Expected the updated copy")
            return
        }
        #expect(next == 2 && updated == version2.text)
        #expect(throws: ContextProfileInstallation.Problem.self) {
            try ContextProfileInstallation.update(version1, at: file, matching: data)
        }
        let manualChange = newData + Data("\nSYNTHETIC personal edit".utf8)
        try manualChange.write(to: file)
        if case .conflict = try ContextProfileInstallation.read(file) {} else { Issue.record("Expected a conflict") }
        #expect(throws: ContextProfileInstallation.Problem.self) {
            try ContextProfileInstallation.update(version1, at: file, matching: newData)
        }
        #expect(throws: ContextProfileInstallation.Problem.self) {
            try ContextProfileInstallation.remove(file, matching: newData)
        }
        #expect(try Data(contentsOf: file) == manualChange)
    }

    private func profile(version: Int, body: String) throws -> ContextCollaborationProfile {
        try ContextRead.collaborationProfile.decode(
            JSONSerialization.data(withJSONObject: ["version": version, "text": body])
        )
    }
}
