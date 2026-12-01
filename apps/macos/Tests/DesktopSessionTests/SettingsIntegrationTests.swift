import AIProviders
import CandidClient
import Foundation
import Testing
@testable import Candid

@MainActor @Suite struct SettingsIntegrationTests {
    @Test func projectConsentRequiresTheMatchingPreviewAndCanBeStopped() async throws {
        let root = syntheticRoot()
        defer { TestCore.finish(root) }
        let folder = root.appendingPathComponent("SYNTHETIC Workspace")
        let project = folder.appendingPathComponent("Sample Project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try "# SYNTHETIC README".write(to: project.appendingPathComponent("README.md"), atomically: true, encoding: .utf8)
        let channel = try #require(try await TestCore.ready(root).channel)
        let model = ConnectorsModel(secrets: InMemorySecretStore(), transport: { body in
            try await channel.send("POST", "/local/connectors", body: body).checked()
        })
        var options = ProjectFolderOptions(path: folder.path)
        let preview = try await model.previewProject(options)
        #expect(preview.projects == 1 && preview.documents == 1 && preview.files == 1)
        await model.refresh()
        #expect(model.projectFolders.isEmpty)

        options.exclusions = "Ignored"
        await #expect(throws: CoreError.self) { try await model.saveProject(options, preview: preview, source: nil) }
        let updatedPreview = try await model.previewProject(options)
        try await model.saveProject(options, preview: updatedPreview, source: nil)
        let source = try #require(model.projectFolders.first)
        #expect(ProjectFolderOptions(source: source)?.exclusions == "ignored")
        #expect(try await model.syncProject(source) == nil)
        let catalog = try await model.projectCatalog(source)
        #expect(catalog.ready && catalog.projects.count == 1 && catalog.files == 1)

        options.exclusions = "Sample Project"
        let scopePreview = try await model.previewProject(options)
        #expect(scopePreview.files == 0)
        try await model.saveProject(options, preview: scopePreview, source: source)
        #expect(model.projectFolders.first?.id == source.id)
        #expect(try await model.syncProject(source) == nil)
        #expect(try await model.projectCatalog(source).files == 0)

        await model.revoke(source)
        #expect(model.error == nil && model.projectFolders.isEmpty)
        await #expect(throws: CoreError.self) { _ = try await model.projectCatalog(source) }
    }

    @Test func dailyBudgetAndLedgerUseTheLocalCore() async throws {
        let root = syntheticRoot()
        defer { TestCore.finish(root) }
        let channel = try #require(try await TestCore.ready(root).channel)
        let budget = ModelBudgetModel()
        await budget.refresh(on: channel)
        #expect(budget.error == nil && budget.limit == 1)
        await budget.save(0, on: channel)
        #expect(budget.error == nil && budget.limit == 0)
        let reopened = ModelBudgetModel()
        await reopened.refresh(on: channel)
        #expect(reopened.limit == 0)
        await reopened.save(0.123456, on: channel)
        await budget.refresh(on: channel)
        #expect(budget.limit == 0.123456)

        let ledger = try await PipelineLedger.load("today", on: channel)
        #expect(ledger.steps.map(\.step) == Array(1...12))
        #expect(ledger.cleaned == 0)
    }

    @Test func manualPricingRetainsCacheRatesAndVisualContextAfterProbe() throws {
        let provider = AIProvider(providerID: "sample-cloud", name: "SYNTHETIC", api: .openaiChat,
                                  baseURL: "https://example.invalid/v1", destination: .cloud)
        let initial = AIModel(providerID: provider.providerID, modelID: "sample/vision", modalities: ["text", "image"],
                              cost: ModelCost(perMtok: .init(input: 1, output: 2, cacheRead: 3), source: .catalog))
        var config = ProviderConfig(providers: [provider], models: [initial])
        try config.setAssignment(RoleAssignment(role: "vision", model: initial.ref))
        let runtime = AIRuntime(store: InMemoryProviderConfigStore(config), secrets: InMemorySecretStore(), sink: InMemoryUsageSink())
        let settings = ModelSettingsModel(runtime: runtime)
        #expect(settings.hasIncompleteRemoteAssignments)
        #expect(settings.savePricing(for: initial.ref, input: 0.0000003, output: 2.5, contextWindow: 32768))
        #expect(!settings.hasIncompleteRemoteAssignments)
        var reprobed = settings.config
        reprobed.merge(probed: [initial], for: provider.providerID)
        #expect(reprobed.model(initial.ref)?.cost?.perMtok == .init(input: 0.0000003, output: 2.5, cacheRead: 3))
        #expect(reprobed.model(initial.ref)?.contextWindow == 32768)
        #expect(reprobed.assignment("vision")?.model == initial.ref)
    }

    private func syntheticRoot() -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("candid-settings-synthetic-" + UUID().uuidString, isDirectory: true)
    }
}
