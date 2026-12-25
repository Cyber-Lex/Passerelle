import Foundation

/// Ce que le panneau de fichiers sait faire, quel que soit le protocole. Les chemins sont absolus.
public protocol RemoteFileSystem: Sendable {
    var name: String { get }
    var supportsModes: Bool { get }
    /// Dossier vide : dossier de départ.
    func list(_ path: String) async throws -> (path: String, files: [RemoteFile])
    func upload(_ local: [String], to dir: String) async throws
    func download(_ files: [RemoteFile], from dir: String, to local: String) async throws
    /// Transfert d'un seul fichier vers un nom exact, pour la modification à distance.
    func get(_ remote: String, _ local: String) async throws
    func put(_ local: String, _ remote: String) async throws
    /// Remplace un fichier modifié sans jamais le laisser à moitié écrit. `original` : copie locale de la version ouverte.
    /// Lève `EditConflict` si le serveur a une autre version, sauf avec `force`.
    func save(_ local: String, _ remote: String, original: String, force: Bool) async throws
    func makeFolder(_ path: String) async throws
    func rename(_ from: String, _ to: String) async throws
    func chmod(_ path: String, _ mode: String) async throws
    func delete(_ files: [RemoteFile], in dir: String) async throws
    /// Faux une fois la connexion fermée.
    var isOpen: Bool { get }

    // File de transferts
    /// Faux (sudo, ce Mac) : le transfert se fait d'un bloc, hors de la file.
    var queued: Bool { get }
    var resumes: (get: Bool, put: Bool) { get }
    /// Octets à relire avant la fin d'un téléchargement interrompu.
    var overlap: Int64 { get }
    /// Vrai si un envoi interrompu laisse un fichier incomplet.
    var keepsPartial: Bool { get }
    func resumeGet(_ remote: String, _ local: String) async throws
    func resumePut(_ local: String, _ remote: String) async throws
    func getAll(_ pairs: [(String, String)]) async throws
    func putAll(_ pairs: [(String, String)]) async throws
}
public extension RemoteFileSystem {
    var supportsModes: Bool { true }
    var isOpen: Bool { true }
    var queued: Bool { true }
    var resumes: (get: Bool, put: Bool) { (false, false) }
    var overlap: Int64 { 0 }
    var keepsPartial: Bool { true }
    func resumeGet(_ remote: String, _ local: String) async throws { try await get(remote, local) }
    func resumePut(_ local: String, _ remote: String) async throws { try await put(local, remote) }
    func getAll(_ pairs: [(String, String)]) async throws { for p in pairs { try await get(p.0, p.1) } }
    func putAll(_ pairs: [(String, String)]) async throws { for p in pairs { try await put(p.0, p.1) } }
}

private func sorted(_ f: [RemoteFile]) -> [RemoteFile] {
    f.sorted { $0.isDirectory != $1.isDirectory ? $0.isDirectory : $0.name.localizedStandardCompare($1.name) == .orderedAscending }
}
public func normalize(_ path: String) -> String {
    var out: [Substring] = []
    for p in path.split(separator: "/") where p != "." { if p == ".." { _ = out.popLast() } else { out.append(p) } }
    return "/" + out.joined(separator: "/")
}
private func same(_ a: String, _ b: String) async -> Bool { await Task.detached { FileManager.default.contentsEqual(atPath: a, andPath: b) }.value }
/// Mène une étape à son terme même si l'opération est annulée : nettoyage, ou écriture déjà commencée.
private func uncancelled<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) async throws -> T { try await Task { try await work() }.value }

/// « rw-r--r-- » en octal ; nil si le serveur ne donne pas de droits Unix.
func octal(_ mode: String) -> String? {
    let m = Array(mode.dropFirst().prefix(9))
    guard m.count == 9 else { return nil }
    var bits = m.enumerated().reduce(0) { "-ST".contains($1.element) ? $0 : $0 | 0o400 >> $1.offset }
    for (i, b) in [(2, 0o4000), (5, 0o2000), (8, 0o1000)] where "sStT".contains(m[i]) { bits |= b }
    return String(bits, radix: 8)
}

/// Pour les serveurs sans shell : envoi sous un nom provisoire, puis renommage.
extension RemoteFileSystem {
    /// Rend vrai si le serveur a déjà le contenu voulu.
    func check(_ local: String, _ remote: String, original: String, force: Bool) async throws -> Bool {
        let now = FileManager.default.temporaryDirectory.appending(path: "passerelle-\(UUID())").path
        defer { try? FileManager.default.removeItem(atPath: now) }
        do { try await get(remote, now) } catch {
            if force { return false }
            try Task.checkCancellation()
            // Distingue un fichier disparu d'une panne.
            let name = (remote as NSString).lastPathComponent
            if try await list((remote as NSString).deletingLastPathComponent).files.contains(where: { $0.name == name }) { throw error }
            throw EditConflict()
        }
        if await same(now, local) { return true }
        if !force, !(await same(now, original)) { throw EditConflict() }
        return false
    }
    func saveByRename(_ local: String, _ remote: String, original: String, force: Bool) async throws {
        if try await check(local, remote, original: original, force: force) { return }
        let dir = (remote as NSString).deletingLastPathComponent, name = (remote as NSString).lastPathComponent
        // Pas de point en tête : beaucoup de serveurs FTP ne listent pas les fichiers cachés.
        let temp = "\(name.prefix(40)).passerelle-\(UUID().uuidString.prefix(8))", tempPath = Mux.join(dir, temp)
        let before = try await list(dir).files.first { $0.name == name }
        func drop() async { if let f = RemoteFile(name: temp, mode: "-", owner: "", size: 0, date: "") { _ = try? await uncancelled { try await delete([f], in: dir) } } }
        // Renommer remplacerait un lien par un fichier : on écrit alors dans sa cible.
        if before?.isLink != true {
            do {
                try await put(local, tempPath)
                if let m = before.flatMap({ octal($0.mode) }) { try? await chmod(tempPath, m) }
                let size = (try FileManager.default.attributesOfItem(atPath: local)[.size] as? Int64) ?? -1
                guard let sent = try await list(dir).files.first(where: { $0.name == temp }), sent.size == size else { throw CommandError("Transfert incomplet : le fichier du serveur n'a pas été modifié.") }
                if before == nil || (sent.owner == before?.owner && sent.group == before?.group && octal(sent.mode) == before.flatMap({ octal($0.mode) })) {
                    if (try? await uncancelled({ try await rename(tempPath, remote) })) != nil { return }
                }
            } catch { await drop(); throw error }
            await drop()
        }
        // Le renommage changerait le propriétaire ou les droits, ou il est refusé : écriture directe, annulée en cas d'échec.
        try await uncancelled {
            do {
                try await put(local, remote)
                guard try await check(local, remote, original: local, force: true) else { throw CommandError("Le contenu relu sur le serveur est différent.") }
            } catch {
                if (try? await put(original, remote)) != nil { throw CommandError("\(error.localizedDescription)\nL'ancien contenu a été rétabli.") }
                throw CommandError("\(error.localizedDescription)\nLe fichier du serveur est peut-être incomplet. Copie d'origine : \(original)")
            }
        }
    }
}

/// Refuse ce qui casserait une commande FTP, sftp ou une configuration curl.
private func line(_ s: String) throws -> String {
    if s.unicodeScalars.contains(where: { $0.value < 32 || $0.value == 127 }) { throw CommandError("Nom de fichier non pris en charge") }
    return s
}
private func isFolder(_ path: String) -> Bool { (try? FileManager.default.attributesOfItem(atPath: path)[.type] as? FileAttributeType) == .typeDirectory }

// MARK: SFTP

extension Mux: RemoteFileSystem {
    public var name: String { "SFTP" }
    public var isOpen: Bool { FileManager.default.fileExists(atPath: controlPath) }
    public func upload(_ local: [String], to dir: String) async throws { try await sftp(upload(local, to: dir) as [String]) }
    public func download(_ files: [RemoteFile], from dir: String, to local: String) async throws {
        try await sftp(download(files.map { Self.join(dir, $0.name) }, to: local))
    }
    public func get(_ remote: String, _ local: String) async throws { try await sftp(["get \(Self.quote(remote)) \(Self.quote(local))"]) }
    public func put(_ local: String, _ remote: String) async throws { try await sftp(["put \(Self.quote(local)) \(Self.quote(remote))"]) }
    public var resumes: (get: Bool, put: Bool) { (true, true) }
    // 64 blocs de 256 Kio peuvent être en route à la fois.
    public var overlap: Int64 { 16 << 20 }
    public func resumeGet(_ remote: String, _ local: String) async throws { try await sftp(["get -a \(Self.quote(remote)) \(Self.quote(local))"]) }
    public func resumePut(_ local: String, _ remote: String) async throws { try await sftp(["put -a \(Self.quote(local)) \(Self.quote(remote))"]) }
    public func getAll(_ pairs: [(String, String)]) async throws { try await sftp(pairs.map { "get \(try Self.quote($0.0)) \(try Self.quote($0.1))" }) }
    public func putAll(_ pairs: [(String, String)]) async throws { try await sftp(pairs.map { "put \(try Self.quote($0.0)) \(try Self.quote($0.1))" }) }
    public func save(_ local: String, _ remote: String, original: String, force: Bool) async throws {
        // Certains comptes n'ont que SFTP, sans shell.
        guard (try? await shell("echo passerelle"))?.contains("passerelle") == true else {
            try Task.checkCancellation()
            guard isOpen else { throw CommandError("La connexion est fermée.") }
            return try await saveByRename(local, remote, original: original, force: force)
        }
        try await commit(local, remote, original: original, force: force) { try await shell($0) }
    }
    /// Le fichier arrive entier dans un dossier privé, puis le serveur le vérifie et le recopie dans l'original :
    /// propriétaire, groupe, droits, ACL et liens sont conservés, et une coupure du réseau ne touche pas l'original.
    func commit(_ local: String, _ remote: String, original: String, force: Bool, run: @escaping @Sendable (String) async throws -> String) async throws {
        func sum(_ path: String) async throws -> String { try await runProcess("/usr/bin/cksum", [path]).split(separator: " ").prefix(2).joined(separator: " ") }
        let new = try await sum(local), old = force ? "" : try await sum(original)
        try await staged(run) { tmp in
            try await put(local, tmp + "/f")
            do { _ = try await uncancelled { try await run(Self.commitScript(tmp + "/f", remote, backup: tmp + "/ancien", new: new, old: old)) } }
            catch where error.localizedDescription.contains("PASSERELLE_CONFLIT") { throw EditConflict() }
        }
    }
    /// `run` efface le dossier : il peut contenir des fichiers de root.
    func staged(_ run: @escaping @Sendable (String) async throws -> String, _ work: (String) async throws -> Void) async throws {
        let dir = try await shell("umask 077; mktemp -d").trimmingCharacters(in: .whitespacesAndNewlines)
        guard dir.hasPrefix("/"), dir.count > 5 else { throw CommandError("Dossier temporaire introuvable") }
        let clean: @Sendable () async -> Void = { _ = try? await uncancelled { try await run("rm -rf -- \(Self.shellQuote(dir))") } }
        do { try await work(dir) } catch {
            // La copie de secours est la seule version saine : ne pas l'effacer.
            if !error.localizedDescription.contains("Copie de secours") { await clean() }
            throw error
        }
        await clean()
    }
    /// `new`, `old` : sommes POSIX « cksum » du fichier envoyé et de la version ouverte (vide : ne pas comparer).
    static func commitScript(_ staged: String, _ target: String, backup: String, new: String, old: String) -> String {
        """
        trap '' HUP INT TERM PIPE; umask 077
        n=\(shellQuote(staged)); t=\(shellQuote(target)); b=\(shellQuote(backup)); new='\(new)'; old='\(old)'
        say() { echo "$1" >&2; exit 1; }
        [ "$(cksum < "$n")" = "$new" ] || say "Transfert incomplet : le fichier du serveur n'a pas été modifié."
        if [ -e "$t" ]; then
          [ -f "$t" ] || say "Ce n'est pas un fichier ordinaire."
          now=$(cksum < "$t") || exit 1
          [ "$now" = "$new" ] && exit 0
          [ -z "$old" ] || [ "$now" = "$old" ] || say PASSERELLE_CONFLIT
          cat "$t" > "$b" || exit 1
          [ "$(cksum < "$b")" = "$now" ] || say "Sauvegarde impossible : le fichier du serveur n'a pas été modifié."
        else [ -z "$old" ] || say PASSERELLE_CONFLIT; umask 022
        fi
        cat "$n" > "$t" && [ "$(cksum < "$t")" = "$new" ] && exit 0
        [ -f "$b" ] || { rm -f "$t"; exit 1; }
        [ "$(cksum < "$t")" = "$now" ] && exit 1
        cat "$b" > "$t" && [ "$(cksum < "$t")" = "$now" ] && say "Écriture impossible : l'ancien contenu a été rétabli."
        say "Écriture interrompue. Copie de secours sur le serveur : $b"
        """
    }
    public func makeFolder(_ path: String) async throws { try await sftp(["mkdir \(Self.quote(path))"]) }
    public func rename(_ from: String, _ to: String) async throws { try await sftp(["rename \(Self.quote(from)) \(Self.quote(to))"]) }
    public func chmod(_ path: String, _ mode: String) async throws { try await sftp(["chmod \(mode) \(Self.quote(path))"]) }
    public func delete(_ files: [RemoteFile], in dir: String) async throws {
        let plain = files.filter { !$0.isDirectory }, folders = files.filter(\.isDirectory)
        if !plain.isEmpty { try await sftp(plain.map { "rm \(try Self.quote(Self.join(dir, $0.name)))" }) }
        // sftp ne sait pas vider un dossier : le shell distant s'en charge.
        if !folders.isEmpty { _ = try await shell("rm -rf -- " + folders.map { Self.shellQuote(Self.join(dir, $0.name)) }.joined(separator: " ")) }
    }
    public func shell(_ command: String, input: String = "") async throws -> String {
        try await runProcess("/usr/bin/ssh", options + ["mux", "sh -c \(Self.shellQuote(Self.ascii(command)))"], input: input)
    }
    /// macOS décompose les accents dans les arguments d'un processus (« é » devient « e » + accent) : la commande viserait
    /// un autre fichier. Elle voyage donc en ASCII, et le shell distant rétablit les octets d'origine.
    static func ascii(_ command: String) -> String {
        if command.utf8.allSatisfy({ $0 < 128 }) { return command }
        let escaped = command.utf8.map { b -> String in
            b == UInt8(ascii: "\\") ? #"\\"# : b < 128 ? String(UnicodeScalar(b)) : "\\0" + String(b, radix: 8)
        }.joined()
        return "eval \"$(printf %b \(shellQuote(escaped)))\""
    }
}

/// Mêmes opérations avec les droits d'administration, par `sudo` sur la connexion ouverte.
public struct SudoFiles: RemoteFileSystem {
    private let mux: Mux, password: String?
    public let name = "sudo"
    public var isOpen: Bool { mux.isOpen }
    public var queued: Bool { false }

    /// Vérifie le mot de passe avant de rendre la main. `ask` n'est appelé que si sudo en demande un.
    public init(mux: Mux, ask: @Sendable () async -> String?) async throws {
        self.mux = mux
        if (try? await mux.shell("sudo -k -n true")) != nil { password = nil } else {
            guard let p = await ask() else { throw CancellationError() }
            password = p
            do { _ = try await run("true") } catch { throw CommandError("sudo a refusé : \(error.localizedDescription)") }
        }
    }

    /// Le mot de passe passe par l'entrée standard, jamais dans les arguments. `-k` : sudo le demande à chaque fois,
    /// il ne peut donc pas rester dans l'entrée de la commande.
    @discardableResult private func run(_ command: String) async throws -> String {
        let sudo = password == nil ? "sudo -k -n" : "sudo -k -S -p ''"
        return try await mux.shell("\(sudo) sh -c \(Mux.shellQuote(command))", input: password.map { $0 + "\n" } ?? "")
    }
    private func q(_ s: String) -> String { Mux.shellQuote(s) }

    public func list(_ path: String) async throws -> (path: String, files: [RemoteFile]) {
        // Dates au format C, noms laissés en UTF-8.
        let out = try await run("unset LC_ALL; LC_TIME=C; export LC_TIME; cd \(path.isEmpty ? "/" : q(path)) && pwd && ls -la")
        let lines = out.split(whereSeparator: \.isNewline).map(String.init)
        guard let cwd = lines.first, cwd.hasPrefix("/") else { throw CommandError("Réponse inattendue") }
        return (cwd, sorted(lines.dropFirst().compactMap(RemoteFile.init(line:))))
    }
    /// sftp n'a pas les droits : les transferts passent par un dossier temporaire privé, toujours effacé.
    private func staged(_ work: (String) async throws -> Void) async throws { try await mux.staged({ try await run($0) }, work) }
    public func save(_ local: String, _ remote: String, original: String, force: Bool) async throws {
        try await mux.commit(local, remote, original: original, force: force) { try await run($0) }
    }
    public func upload(_ local: [String], to dir: String) async throws {
        try await staged { tmp in
            try await mux.upload(local, to: tmp)
            // Sans préserver le propriétaire : les nouveaux fichiers sont à root, les fichiers remplacés gardent le leur.
            for f in local { try await run("cp -R -- \(q(Mux.join(tmp, (f as NSString).lastPathComponent))) \(q(dir))/") }
        }
    }
    public func download(_ files: [RemoteFile], from dir: String, to local: String) async throws {
        let user = try await mux.shell("id -u").trimmingCharacters(in: .whitespacesAndNewlines)
        guard Int(user) != nil else { throw CommandError("Réponse inattendue") }
        try await staged { tmp in
            for f in files { try await run("cp -R -- \(q(Mux.join(dir, f.name))) \(q(tmp))/ && chown -R \(user) \(q(tmp))") }
            try await mux.download(files, from: tmp, to: local)
        }
    }
    public func get(_ remote: String, _ local: String) async throws {
        let user = try await mux.shell("id -u").trimmingCharacters(in: .whitespacesAndNewlines)
        guard Int(user) != nil else { throw CommandError("Réponse inattendue") }
        try await staged { tmp in
            try await run("[ -f \(q(remote)) ] || { echo 'Fichier absent ou spécial' >&2; exit 1; }; cp -- \(q(remote)) \(q(tmp + "/f")) && chown \(user) \(q(tmp + "/f"))")
            try await mux.get(tmp + "/f", local)
        }
    }
    // « cat > » garde le propriétaire et les droits du fichier d'origine.
    public func put(_ local: String, _ remote: String) async throws {
        try await staged { tmp in try await mux.put(local, tmp + "/f"); try await run("cat \(q(tmp + "/f")) > \(q(remote))") }
    }
    public func makeFolder(_ path: String) async throws { try await run("mkdir -- \(q(path))") }
    public func rename(_ from: String, _ to: String) async throws { try await run("mv -- \(q(from)) \(q(to))") }
    public func chmod(_ path: String, _ mode: String) async throws { try await run("chmod \(q(mode)) \(q(path))") }
    public func delete(_ files: [RemoteFile], in dir: String) async throws {
        try await run("rm -rf -- " + files.map { q(Mux.join(dir, $0.name)) }.joined(separator: " "))
    }
}

// MARK: ce Mac

public struct LocalFiles: RemoteFileSystem {
    public let name = "Ce Mac"
    public var queued: Bool { false }
    public init() {}
    private var fm: FileManager { .default }
    public func list(_ path: String) async throws -> (path: String, files: [RemoteFile]) {
        let dir = normalize(path.isEmpty ? NSHomeDirectory() : (path as NSString).expandingTildeInPath)
        return (dir, sorted(try fm.contentsOfDirectory(atPath: dir).compactMap { n in
            guard let a = try? fm.attributesOfItem(atPath: Mux.join(dir, n)) else { return nil }
            let type = a[.type] as? FileAttributeType, bits = (a[.posixPermissions] as? Int) ?? 0
            let mode = (type == .typeDirectory ? "d" : type == .typeSymbolicLink ? "l" : "-") + "rwxrwxrwx".enumerated().map { bits & (0o400 >> $0.offset) != 0 ? String($0.element) : "-" }.joined()
            return RemoteFile(name: n, mode: mode, owner: a[.ownerAccountName] as? String ?? "", size: (a[.size] as? Int64) ?? 0,
                              date: ((a[.modificationDate] as? Date) ?? .distantPast).formatted(date: .numeric, time: .shortened))
        }))
    }
    private func copy(_ from: String, _ to: String) throws {
        if from == to { return }
        if to.hasPrefix(from + "/") { throw CommandError("Un dossier ne peut pas être copié dans lui-même") }
        // Copie à côté puis remplacement : une copie interrompue ne détruit pas l'ancien fichier.
        let tmp = to + ".\(UUID().uuidString.prefix(8))"
        do {
            try fm.copyItem(atPath: from, toPath: tmp)
            if fm.fileExists(atPath: to) { _ = try fm.replaceItemAt(URL(fileURLWithPath: to), withItemAt: URL(fileURLWithPath: tmp)) } else { try fm.moveItem(atPath: tmp, toPath: to) }
        } catch { try? fm.removeItem(atPath: tmp); throw error }
    }
    public func upload(_ local: [String], to dir: String) async throws { for f in local { try copy(f, Mux.join(dir, (f as NSString).lastPathComponent)) } }
    public func download(_ files: [RemoteFile], from dir: String, to local: String) async throws { for f in files { try copy(Mux.join(dir, f.name), Mux.join(local, f.name)) } }
    public func get(_ remote: String, _ local: String) async throws { try copy(remote, local) }
    public func put(_ local: String, _ remote: String) async throws { try copy(local, remote) }
    public func save(_ local: String, _ remote: String, original: String, force: Bool) async throws { try copy(local, remote) }
    public func makeFolder(_ path: String) async throws { try fm.createDirectory(atPath: path, withIntermediateDirectories: false) }
    public func rename(_ from: String, _ to: String) async throws { try fm.moveItem(atPath: from, toPath: to) }
    public func chmod(_ path: String, _ mode: String) async throws { try fm.setAttributes([.posixPermissions: Int(mode, radix: 8) ?? 0o644], ofItemAtPath: path) }
    /// Vers la corbeille : une erreur reste réparable.
    public func delete(_ files: [RemoteFile], in dir: String) async throws { for f in files { try fm.trashItem(at: URL(fileURLWithPath: Mux.join(dir, f.name)), resultingItemURL: nil) } }
}

// MARK: curl

/// Lance curl. Adresse et identifiants passent par l'entrée standard, donc invisibles dans la liste des processus.
private func curl(_ options: [(String, String?)]) async throws -> String {
    let config = try options.map { k, v in
        guard let v else { return k }
        return "\(k) = \"" + (try line(v)).replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
    }
    return try await runProcess("/usr/bin/curl", ["-q", "-K", "-"], input: (["silent", "show-error", "connect-timeout = 20"] + config).joined(separator: "\n") + "\n")
}
private let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
private func encode(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: unreserved) ?? "" }

/// Transferts de dossiers pour les protocoles qui ne connaissent que des fichiers.
private protocol FileByFile: RemoteFileSystem {
    func deleteFile(_ path: String) async throws
    func deleteFolder(_ path: String) async throws
}
extension FileByFile {
    public func upload(_ local: [String], to dir: String) async throws {
        for f in local {
            let target = Mux.join(dir, (f as NSString).lastPathComponent)
            if isFolder(f) {
                try? await makeFolder(target)   // existe peut-être déjà
                try await upload(try FileManager.default.contentsOfDirectory(atPath: f).map { Mux.join(f, $0) }, to: target)
            } else { try await put(f, target) }
        }
    }
    public func download(_ files: [RemoteFile], from dir: String, to local: String) async throws {
        for f in files {
            let source = Mux.join(dir, f.name), target = Mux.join(local, f.name)
            if f.isDirectory {
                try FileManager.default.createDirectory(atPath: target, withIntermediateDirectories: true)
                try await download(try await list(source).files.filter { !$0.isLink }, from: source, to: target)
            } else { try await get(source, target) }
        }
    }
    public func delete(_ files: [RemoteFile], in dir: String) async throws {
        for f in files {
            let path = Mux.join(dir, f.name)
            if f.isDirectory { try await delete(try await list(path).files, in: path); try await deleteFolder(path) } else { try await deleteFile(path) }
        }
    }
}

public struct FTPFiles: FileByFile {
    private let base: String, common: [(String, String?)], tls: Bool
    private final class Flag: @unchecked Sendable { private let lock = NSLock(); private var v = false; var on: Bool { get { lock.withLock { v } } set { lock.withLock { v = newValue } } } }
    private let tls12 = Flag()
    public let name = "FTP"
    public init(_ s: Session, password: String) throws {
        try s.validate()
        base = "ftp://\(s.host.contains(":") ? "[\(s.host)]" : s.host):\(s.port ?? 21)/"
        tls = s.tls
        common = [("user", "\(s.user.isEmpty ? "anonymous" : s.user):\(password)"), ("ftp-skip-pasv-ip", nil)] + (s.tls ? [("ssl-reqd", nil)] : [])
    }
    /// « %2F » en tête : chemin absolu, et non relatif au dossier de départ (RFC 1738).
    private func url(_ path: String, folder: Bool = false) -> String {
        let p = path.split(separator: "/").map { encode(String($0)) }.joined(separator: "/")
        return base + "%2F" + p + (folder && !p.isEmpty ? "/" : "")
    }
    private func run(_ o: [(String, String?)]) async throws -> String {
        let limit: [(String, String?)] = [("tls-max", "1.2")]
        if tls12.on { return try await curl(common + limit + o) }
        // Beaucoup de serveurs exigent que le canal de données reprenne la session TLS (réponse 425) : curl ne sait le faire qu'en TLS 1.2.
        do { return try await curl(common + o) } catch where tls && error.localizedDescription.contains("425") {
            let r = try await curl(common + limit + o); tls12.on = true; return r
        }
    }
    /// Commandes FTP sans transfert.
    private func quote(_ commands: [String]) async throws { _ = try await run([("url", base), ("head", nil), ("output", "/dev/null")] + commands.map { ("quote", $0) }) }

    public func list(_ path: String) async throws -> (path: String, files: [RemoteFile]) {
        let dir = path.isEmpty ? try await run([("url", base), ("head", nil), ("output", "/dev/null"), ("write-out", "%{ftp_entry_path}")]) : path
        let out = try await run([("url", url(normalize(dir), folder: true))])
        return (normalize(dir), sorted(out.split(whereSeparator: \.isNewline).compactMap { RemoteFile(line: String($0)) ?? RemoteFile(dosLine: String($0)) }))
    }
    public func get(_ remote: String, _ local: String) async throws { _ = try await run([("url", url(remote)), ("output", local)]) }
    public var resumes: (get: Bool, put: Bool) { (true, true) }
    public func resumeGet(_ remote: String, _ local: String) async throws { _ = try await run([("url", url(remote)), ("output", local), ("continue-at", "-")]) }
    public func resumePut(_ local: String, _ remote: String) async throws { _ = try await run([("url", url(remote)), ("upload-file", local), ("continue-at", "-")]) }
    public func put(_ local: String, _ remote: String) async throws { _ = try await run([("url", url(remote)), ("upload-file", local)]) }
    public func save(_ local: String, _ remote: String, original: String, force: Bool) async throws { try await saveByRename(local, remote, original: original, force: force) }
    public func makeFolder(_ path: String) async throws { try await quote(["MKD \(path)"]) }
    public func rename(_ from: String, _ to: String) async throws { try await quote(["RNFR \(from)", "RNTO \(to)"]) }
    public func chmod(_ path: String, _ mode: String) async throws { try await quote(["SITE CHMOD \(mode) \(path)"]) }
    fileprivate func deleteFile(_ path: String) async throws { try await quote(["DELE \(path)"]) }
    fileprivate func deleteFolder(_ path: String) async throws { try await quote(["RMD \(path)"]) }
}

/// Stockage S3 : la racine liste les compartiments, le premier dossier d'un chemin est un compartiment.
public struct S3Files: FileByFile {
    private let base: String, common: [(String, String?)]
    public let name = "S3", supportsModes = false
    public init(_ s: Session, secret: String) throws {
        try s.validate()
        let region = s.region.isEmpty ? "us-east-1" : s.region, host = s.host.isEmpty ? "s3.\(region).amazonaws.com" : s.host
        base = "\(s.tls ? "https" : "http")://\(host)\(s.port.map { ":\($0)" } ?? "")/"
        common = [("user", "\(s.user):\(secret)"), ("aws-sigv4", "aws:amz:\(region):s3"), ("fail-with-body", nil)]
    }
    private func url(_ path: String) -> String { base + path.split(separator: "/").map { encode(String($0)) }.joined(separator: "/") }
    private func run(_ o: [(String, String?)]) async throws -> String { try await curl(common + o) }

    public func list(_ path: String) async throws -> (path: String, files: [RemoteFile]) {
        let dir = normalize(path), parts = dir.split(separator: "/", maxSplits: 1).map(String.init)
        guard let bucket = parts.first else {
            let doc = try XMLDocument(xmlString: try await run([("url", base)]))
            return ("/", try doc.nodes(forXPath: "//*[local-name()='Bucket']/*[local-name()='Name']").compactMap { RemoteFile(name: $0.stringValue ?? "", mode: "d", owner: "", size: 0, date: "") })
        }
        let prefix = parts.count > 1 ? parts[1] + "/" : ""
        var files: [RemoteFile] = [], token: String?
        repeat {
            let query = (token.map { "continuation-token=\(encode($0))&" } ?? "") + "delimiter=%2F&list-type=2&prefix=\(encode(prefix))"
            let root = try XMLDocument(xmlString: try await run([("url", url(bucket) + "?" + query)])).rootElement()
            for e in root?.children ?? [] {
                func text(_ n: String) -> String { (e.children ?? []).first { $0.localName == n }?.stringValue ?? "" }
                if e.localName == "CommonPrefixes", let f = RemoteFile(name: String(text("Prefix").dropFirst(prefix.count).dropLast()), mode: "d", owner: "", size: 0, date: "") { files.append(f) }
                // L'objet « dossier/ » vide qui matérialise le dossier lui-même a un nom vide : ignoré.
                if e.localName == "Contents", let f = RemoteFile(name: String(text("Key").dropFirst(prefix.count)), mode: "-", owner: "", size: Int64(text("Size")) ?? 0, date: text("LastModified").prefix(16).replacingOccurrences(of: "T", with: " ")) { files.append(f) }
            }
            token = root?.children?.first { $0.localName == "NextContinuationToken" }?.stringValue
        } while token?.isEmpty == false
        return (dir, sorted(files))
    }
    public func get(_ remote: String, _ local: String) async throws { _ = try await run([("url", url(remote)), ("output", local)]) }
    // shortcut: un envoi S3 repart du début, passer à l'envoi en plusieurs parties pour des fichiers de plusieurs Go.
    public var resumes: (get: Bool, put: Bool) { (true, false) }
    public var keepsPartial: Bool { false }
    public func resumeGet(_ remote: String, _ local: String) async throws { _ = try await run([("url", url(remote)), ("output", local), ("continue-at", "-")]) }
    public func put(_ local: String, _ remote: String) async throws { _ = try await run([("url", url(remote)), ("upload-file", local)]) }
    /// Un envoi S3 est atomique : l'ancien objet reste en place jusqu'à la fin.
    public func save(_ local: String, _ remote: String, original: String, force: Bool) async throws {
        if try await !check(local, remote, original: original, force: force) { try await put(local, remote) }
    }
    public func makeFolder(_ path: String) async throws {
        let isBucket = path.split(separator: "/").count == 1
        _ = try await run([("url", url(path) + (isBucket ? "" : "/")), ("request", "PUT"), ("data", "")])
    }
    public func rename(_ from: String, _ to: String) async throws {
        // shortcut: S3 n'a pas de renommage, la copie côté serveur ne traite ici qu'un fichier de 5 Go au plus.
        if try await list((from as NSString).deletingLastPathComponent).files.first(where: { $0.name == (from as NSString).lastPathComponent })?.isDirectory == true { throw CommandError("S3 ne permet pas de renommer un dossier") }
        _ = try await run([("url", url(to)), ("request", "PUT"), ("header", "x-amz-copy-source: /" + url(from).dropFirst(base.count))])
        try await deleteFile(from)
    }
    public func chmod(_ path: String, _ mode: String) async throws { throw CommandError("S3 n'a pas de permissions Unix") }
    fileprivate func deleteFile(_ path: String) async throws { _ = try await run([("url", url(path)), ("request", "DELETE")]) }
    fileprivate func deleteFolder(_ path: String) async throws { _ = try await run([("url", url(path) + (path.split(separator: "/").count == 1 ? "" : "/")), ("request", "DELETE")]) }
}
