import Foundation
import Observation

/// Le fichier du serveur a changé depuis son ouverture.
public struct EditConflict: LocalizedError {
    public var errorDescription: String? { "Le fichier a été modifié ou supprimé sur le serveur depuis son ouverture." }
}

/// Un fichier distant ouvert dans un éditeur du Mac. La copie locale n'est effacée qu'une fois renvoyée.
@MainActor @Observable public final class RemoteEdit: Identifiable {
    /// Au-delà, un éditeur de texte devient pénible : l'interface demande confirmation.
    public nonisolated static let largeSize: Int64 = 20 << 20

    public nonisolated let id = UUID()
    /// Remplacé après une reconnexion.
    public var fs: any RemoteFileSystem
    public let remote: String, local: URL
    public private(set) var sending = false
    public private(set) var failure: Error?
    @ObservationIgnored private var sent: Date?
    @ObservationIgnored private var failed: Date?
    private var folder: URL { local.deletingLastPathComponent().deletingLastPathComponent() }
    private var original: URL { folder.appending(path: "origine") }

    public var name: String { local.lastPathComponent }
    public var isConflict: Bool { failure is EditConflict }
    /// Vrai si l'éditeur a enregistré quelque chose que le serveur n'a pas.
    public var isDirty: Bool { let m = modified; return m != nil && m != sent }
    /// Nouvel enregistrement depuis le dernier échec : inutile de réessayer avant.
    public var savedSinceFailure: Bool { modified != failed }
    private var modified: Date? { (try? FileManager.default.attributesOfItem(atPath: local.path))?[.modificationDate] as? Date }

    /// Télécharge le fichier dans un dossier privé créé dans `parent`.
    public init(_ fs: any RemoteFileSystem, _ remote: String, in parent: URL) async throws {
        self.fs = fs; self.remote = remote
        let folder = parent.appending(path: UUID().uuidString)
        local = folder.appending(path: "copie").appending(path: (remote as NSString).lastPathComponent)
        do {
            try FileManager.default.createDirectory(at: local.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try await fs.get(remote, local.path)
            // sftp et cp recopient les droits : un fichier en lecture seule bloquerait l'éditeur.
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: local.path)
            try FileManager.default.copyItem(at: local, to: original)
        } catch { try? FileManager.default.removeItem(at: folder); throw error }
        sent = modified
    }

    /// Renvoie le fichier s'il a changé. Après un échec, attend un nouvel enregistrement ou `retry`.
    /// `force` : écrase une version plus récente du serveur. Rend vrai si le serveur a été mis à jour.
    @discardableResult public func sync(retry: Bool = false, force: Bool = false) async throws -> Bool {
        guard !sending, let now = modified, now != sent, retry || force || now != failed else { return false }
        // L'éditeur écrit peut-être encore.
        guard now.timeIntervalSinceNow < -0.3 else { return false }
        sending = true; defer { sending = false }
        let snapshot = folder.appending(path: "envoi"), original = original, local = local, fs = fs, remote = remote
        do {
            let changed = try await Task.detached {
                try? FileManager.default.removeItem(at: snapshot)
                try FileManager.default.copyItem(at: local, to: snapshot)
                return !FileManager.default.contentsEqual(atPath: snapshot.path, andPath: original.path)
            }.value
            guard modified == now else { return false }
            if changed || force {
                try await fs.save(snapshot.path, remote, original: original.path, force: force)
                _ = try FileManager.default.replaceItemAt(original, withItemAt: snapshot)
            }
            sent = now; failed = nil; failure = nil
            return changed || force
        } catch { failed = now; failure = error; throw error }
    }

    /// Efface la copie locale.
    public func discard() { try? FileManager.default.removeItem(at: folder) }
}
