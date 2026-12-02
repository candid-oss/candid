import Foundation
import CandidLocalization

extension MediaWorkspaceStore {
    /// Recordings saved on this Mac that the library has not taken yet; they are retried on their own and shown
    /// only as a warning while that keeps failing.
    var pendingRecordingCount: Int { Set(recordingInventory.pending.map(\.recordingID)).count }

    /// Startup recovery and boundary uploads use the same stable IDs and outbox.
    /// Receipts survive successful uploads and intentional media-library deletion.
    func syncRecordings() async {
        guard !isDemo, !capture.isStartingRecording else { return }
        if recordingSyncing { recordingSyncAgain = true; return }
        recordingSyncing = true; recordingScanning = true
        defer {
            recordingSyncing = false; recordingScanning = false
            if recordingSyncAgain {
                recordingSyncAgain = false
                Task { await self.syncRecordings() }
            }
        }
        let journal = recordingJournal
        let active = capture.recordingID
        do {
            let inventory = try await Task.detached(priority: .utility) { try journal.recover(excluding: active) }.value
            recordingScanning = false
            recordingInventory = inventory
            recordingWarning = inventory.warnings.first
            recordingRecoveryLoaded = true
            let client = try MediaLibraryClient(profile: profile)
            for segment in inventory.pending {
                // Revalidate immediately before upload; changed bytes never reuse an ID.
                try await Task.detached(priority: .utility) {
                    let verified = try RecordingJournal.validate(journal.file(segment, segment.mediaSuffix), sampleRate: segment.sampleRate)
                    guard verified.hash == segment.sha256, verified.frames == segment.sampleCount else { throw RecordingJournalError.invalid }
                }.value
                let item: MediaLibraryRecord
                do { item = try await client.upload(segment.draft, file: journal.file(segment, segment.mediaSuffix)) }
                catch MediaWorkspaceError.rejected(409, _) {
                    guard try await client.recordingWasDeleted(segment.recordingID) else { throw MediaWorkspaceError.malformed }
                    // An authenticated, matching tombstone is a terminal acknowledgement.
                    try await Task.detached(priority: .utility) { try journal.acknowledge(segment) }.value
                    recordingInventory.pending.removeAll { $0.id == segment.id }
                    continue
                }
                guard item.id == segment.recordingID,
                      item.recordingParts?.contains(where: { $0.id == segment.id && $0.sampleStart == segment.sampleStart && $0.sampleCount == segment.sampleCount }) == true
                else { throw MediaWorkspaceError.malformed }
                try await Task.detached(priority: .utility) { try journal.acknowledge(segment) }.value
                recordingInventory.pending.removeAll { $0.id == segment.id }
                replace(item)
            }
            let pendingIDs = Set(inventory.pending.map(\.id))
            for segment in inventory.segments where !pendingIDs.contains(segment.id) {
                do { replace(try await client.linkRecording(segment.draft)) }
                catch MediaWorkspaceError.rejected(404, _) { continue } // Deleted original stays deleted.
                catch MediaWorkspaceError.rejected(409, _) { continue } // Recording tombstone wins.
            }
            for id in Set(inventory.segments.map(\.recordingID)) {
                let session = try JSONDecoder().decode(RecordingSession.self, from: Data(contentsOf: journal.directory(id).appendingPathComponent("session.json")))
                // Re-send state after lost receipts, including stops exactly at a boundary.
                do { replace(try await client.recordingState(id, state: session.state)) }
                catch MediaWorkspaceError.rejected(404, _) { continue }
                catch MediaWorkspaceError.rejected(409, _) { continue }
            }
        } catch {
            recordingWarning = (recordingInventory.pending.isEmpty ? L("资料库暂时无法连接，请重试。") : L("已保存录音留在本机，等待入库。")) + error.localizedDescription
        }
    }
}

extension RecordingSegment {
    var draft: MediaDraft {
        MediaDraft(id: id, filename: filename, storedName: stem + mediaSuffix, kind: "audio",
                   source: (input ?? .microphone).source, occurredAt: occurredAt, needsReview: false,
                   recording: RecordingUpload(recordingID: recordingID, segmentIndex: index, sampleStart: sampleStart,
                                              sampleCount: sampleCount, sampleRate: sampleRate,
                                              startedAt: occurredAt.addingTimeInterval(-Double(sampleStart) / Double(sampleRate))))
    }
}
