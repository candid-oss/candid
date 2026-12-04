import CandidClient
import Foundation
import Testing
@testable import Candid

@MainActor @Suite struct OrganizationControlTests {
    @Test func settingsAndOnboardingUseTheActiveLibraryValue() async throws {
        let root = URL(fileURLWithPath: "/tmp/i3organization-" + UUID().uuidString.prefix(8), isDirectory: true)
        defer { TestCore.finish(root) }
        let core = try await TestCore.ready(root, cutover: false)
        let channel = try #require(core.channel)
        let organization = OrganizationControl(channel: { channel })
        struct Readback: Decodable { let enabled: Bool }
        func readCore() async throws -> Bool {
            let result: Readback = try await channel.post("/local/workflows", body: ["action": "organization"])
            return result.enabled
        }

        #expect(organization.enabled == nil)
        await organization.refresh()
        #expect(organization.enabled == true)
        #expect(try await readCore())

        let guide = OnboardingModel()
        #expect(guide.step == .capture)
        #expect(try await readCore())   // Merely opening the guide leaves organization unchanged.
        #expect(await guide.prepareRecording(recordsOnly: true, existingLibrary: false, organization: organization))
        #expect(organization.enabled == false)
        #expect(try await !readCore())

        let reopenedSettings = OrganizationControl(channel: { channel })
        await reopenedSettings.refresh()
        #expect(reopenedSettings.enabled == false)

        // Reopening the guide with a configured model preserves a previously paused library.
        let returningGuide = OnboardingModel(firstRun: false)
        #expect(await returningGuide.prepareRecording(recordsOnly: false, existingLibrary: true, organization: reopenedSettings))
        #expect(try await !readCore())
        #expect(await reopenedSettings.setEnabled(true))
        #expect(try await readCore())
    }

    @Test func failedWriteRereadsBeforeDisplayingAChoice() async {
        var requests: [OrganizationControl.Action] = []
        var stored = true
        var replyLostAfterWrite = false
        var readUnavailable = false
        let organization = OrganizationControl { action in
            requests.append(action)
            switch action {
            case .read:
                if readUnavailable { throw CoreError.badResponse }
                return stored
            case .set(let value):
                if replyLostAfterWrite { stored = value }
                throw CoreError.badResponse
            }
        }
        await organization.refresh()
        #expect(await !organization.setEnabled(false))
        #expect(organization.enabled == true)
        #expect(organization.problem != nil)
        #expect(requests == [.read, .set(false), .read])

        replyLostAfterWrite = true
        #expect(await organization.setEnabled(false))
        #expect(organization.enabled == false)
        #expect(organization.problem == nil)

        readUnavailable = true
        #expect(await !organization.setEnabled(true))
        #expect(organization.enabled == nil)
        #expect(organization.problem != nil)

        readUnavailable = false
        await organization.refresh()
        #expect(organization.enabled == true)
        #expect(organization.problem == nil)
    }
}
