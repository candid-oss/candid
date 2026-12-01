import CandidClient
import CryptoKit
import Foundation

/// A separately installed copy, in a directory the user explicitly selects.
enum ContextProfileInstallation {
    static let filename = "Candid-Collaboration.md"
    private static let prefix = "<!-- Candid collaboration profile "

    enum Read: Sendable {
        case missing
        case managed(version: Int, text: String, data: Data)
        case conflict
    }

    enum Problem: Error {
        case changed
    }

    static func read(_ url: URL) throws -> Read {
        do {
            let attributes = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
            guard attributes.isRegularFile == true, attributes.isSymbolicLink != true,
                  let size = attributes.fileSize, size <= 256 * 1024 else { return .conflict }
            let data = try Data(contentsOf: url)
            guard let contents = String(data: data, encoding: .utf8),
                  let end = contents.firstIndex(of: "\n") else { return .conflict }
            let header = contents[..<end]
            guard header.hasPrefix(prefix), header.hasSuffix(" -->") else { return .conflict }
            let fields = header.dropFirst(prefix.count).dropLast(4).split(separator: " ")
            let text = String(contents[contents.index(after: end)...])
            guard fields.count == 2, let version = Int(fields[0]),
                  fields[1] == digest(text) else { return .conflict }
            return .managed(version: version, text: text, data: data)
        } catch let error as NSError where error.domain == NSCocoaErrorDomain &&
            (error.code == NSFileReadNoSuchFileError || error.code == NSFileNoSuchFileError) {
            return .missing
        }
    }

    static func install(_ profile: ContextCollaborationProfile, at url: URL) throws {
        try contents(profile).write(to: url, options: .withoutOverwriting)
    }

    static func update(_ profile: ContextCollaborationProfile, at url: URL, matching oldData: Data) throws {
        try check(url, matching: oldData)
        try contents(profile).write(to: url, options: .atomic)
    }

    static func remove(_ url: URL, matching oldData: Data) throws {
        try check(url, matching: oldData)
        try FileManager.default.trashItem(at: url, resultingItemURL: nil)
    }

    private static func check(_ url: URL, matching oldData: Data) throws {
        guard case .managed(_, _, let current) = try read(url), current == oldData else { throw Problem.changed }
    }

    private static func contents(_ profile: ContextCollaborationProfile) -> Data {
        Data("\(prefix)\(profile.version) \(digest(profile.text)) -->\n\(profile.text)".utf8)
    }

    private static func digest(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
