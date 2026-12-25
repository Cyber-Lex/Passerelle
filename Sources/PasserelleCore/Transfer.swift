import Darwin
import Foundation
import Observation

/// Donne le numéro du processus lancé par `runProcess`, pour suivre sa lecture du fichier envoyé.
enum ProcessProbe { @TaskLocal static var started: (@Sendable (pid_t) -> Void)? }

/// Position de lecture d'un fichier par un autre processus de l'utilisateur : ni sftp ni curl ne donnent leur avancement hors d'un terminal.
func readOffset(of pid: pid_t, in path: String) -> Int64? {
    var st = stat(); guard stat(path, &st) == 0 else { return nil }
    let size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0); guard size > 0 else { return nil }
    var fds = [proc_fdinfo](repeating: proc_fdinfo(), count: Int(size) / MemoryLayout<proc_fdinfo>.stride)
    let got = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, &fds, size)
    for fd in fds.prefix(max(0, Int(got) / MemoryLayout<proc_fdinfo>.stride)) where fd.proc_fdtype == UInt32(PROX_FDTYPE_VNODE) {
        var v = vnode_fdinfowithpath()
        guard proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEPATHINFO, &v, Int32(MemoryLayout<vnode_fdinfowithpath>.size)) > 0 else { continue }
        if v.pvip.vip_vi.vi_stat.vst_ino == UInt64(st.st_ino), v.pvip.vip_vi.vi_stat.vst_dev == UInt32(bitPattern: st.st_dev) { return v.pfi.fi_offset }
    }
    return nil
}
private func localSize(_ path: String) -> Int64? { (try? FileManager.default.attributesOfItem(atPath: path)[.size]) as? Int64 }

/// Un élément de la file : un fichier, ou un dossier avec tout son contenu. Se met en pause et reprend où il en était.
@MainActor @Observable public final class Transfer: Identifiable {
    public enum State: Equatable, Sendable { case waiting, running, paused, done, cancelled, failed(String) }
    private struct Piece { let source: String, target: String, size: Int64, version: String }

    public nonisolated let id = UUID()
    public let name: String, isUpload: Bool
    /// Dossier d'arrivée.
    public let destination: String
    public private(set) var state = State.waiting
    /// Nil tant que le contenu n'est pas compté, ou si le système de fichiers ne sait pas le dire.
    public private(set) var total: Int64?
    public private(set) var done: Int64 = 0
    public private(set) var speed = 0.0         // octets par seconde
    /// Remplacé après une reconnexion.
    @ObservationIgnored public var fs: any RemoteFileSystem
    /// Reste à signaler après une annulation.
    public private(set) var note = ""

    @ObservationIgnored private let source: String
    @ObservationIgnored private let file: RemoteFile?
    @ObservationIgnored private var pieces: [Piece]?
    @ObservationIgnored private var next = 0
    @ObservationIgnored private var finished: Int64 = 0
    @ObservationIgnored private var partial: Int?       // élément commencé, dont le début est déjà arrivé
    @ObservationIgnored private var created = false     // le fichier d'arrivée n'existait pas avant nous
    @ObservationIgnored private var task: Task<Void, Error>?
    @ObservationIgnored private var wanted = State.paused
    @ObservationIgnored private var pid: pid_t = 0

    public init(upload local: String, to dir: String, on fs: any RemoteFileSystem) {
        self.fs = fs; source = local; destination = dir; file = nil; isUpload = true; name = (local as NSString).lastPathComponent
    }
    public init(download f: RemoteFile, from dir: String, to local: String, on fs: any RemoteFileSystem) {
        self.fs = fs; source = Mux.join(dir, f.name); destination = local; file = f; isUpload = false; name = f.name
    }

    public var isFinished: Bool { state == .done || state == .cancelled }
    public var secondsLeft: Double? { guard state == .running, speed > 1, let total, total > done else { return nil }; return Double(total - done) / speed }

    public func pause() { if state == .waiting { state = .paused } else if state == .running { wanted = .paused; task?.cancel() } }
    /// Remet dans la file après une pause ou un échec.
    public func retry() { if case .failed = state { state = .waiting } else if state == .paused { state = .waiting } }
    /// Arrête tout de suite le programme de transfert ; le reste incomplet est ensuite effacé.
    public func cancel() async {
        if isFinished { return }
        if state == .running { abandon(); return }
        state = .cancelled; await clean()
    }
    /// Version immédiate, quand l'onglet ou l'application se ferme.
    public func abandon() {
        if state == .running { wanted = .cancelled; task?.cancel() } else if !isFinished { state = .cancelled }
        dropParts()
    }

    public func run() async {
        guard state == .waiting else { return }
        state = .running; wanted = .paused; note = ""
        let work = Task { try await self.work() }; task = work
        let meter = Task { await self.measure() }
        do { try await work.value; state = .done; if let total { done = total } }
        catch { state = work.isCancelled ? wanted : .failed(error.localizedDescription) }
        meter.cancel(); task = nil; speed = 0
        if state == .cancelled { await clean() }
    }

    private func part(_ p: Piece) -> String { p.target + ".passerelle-part" }
    private func clean() async {
        dropParts()
        guard isUpload, let pieces, next < pieces.count, partial == next else { return }
        let p = pieces[next], dir = (p.target as NSString).deletingLastPathComponent
        if created, let f = RemoteFile(name: (p.target as NSString).lastPathComponent, mode: "-", owner: "", size: 0, date: "") {
            if (try? await fs.delete([f], in: dir)) != nil { return }
        }
        if fs.keepsPartial { note = "Fichier incomplet sur le serveur : \(p.target)" }
    }

    private func dropParts() {
        guard !isUpload, let pieces, next < pieces.count else { return }
        for p in pieces[next...].prefix(Self.batch) { try? FileManager.default.removeItem(atPath: part(p)) }
    }

    // MARK: travail

    private static let batch = 40, small: Int64 = 4 << 20
    private func work() async throws {
        guard fs.isOpen else { throw CommandError("La connexion est fermée. Reconnectez l'onglet puis reprenez.") }
        if pieces == nil { let p = try await plan(); pieces = p; total = p.reduce(0) { $0 + $1.size } }
        let pieces = pieces ?? []
        while next < pieces.count {
            try Task.checkCancellation()
            // Les petits fichiers partent par lots : une commande chacun serait lent pour un dossier bien rempli.
            let lot = partial == next ? [] : Array(pieces[next...].prefix(Self.batch).prefix { $0.size < Self.small })
            if lot.count > 1 {
                if isUpload { try await fs.putAll(lot.map { ($0.source, $0.target) }) } else {
                    try await fs.getAll(lot.map { ($0.source, part($0)) }); for p in lot { try land(p) }
                }
                finished += lot.reduce(0) { $0 + $1.size }; next += lot.count
            } else {
                try await one(pieces[next]); finished += pieces[next].size; next += 1
            }
            partial = nil; done = finished
        }
    }
    private func land(_ p: Piece) throws {
        guard Darwin.rename(part(p), p.target) == 0 else { let e = String(cString: strerror(errno)); throw CommandError("\(p.target) : \(e)") }
    }
    private func remote(_ path: String) async throws -> RemoteFile? {
        let name = (path as NSString).lastPathComponent
        return try await fs.list((path as NSString).deletingLastPathComponent).files.first { $0.name == name }
    }
    private static func version(local path: String) throws -> String {
        let a = try FileManager.default.attributesOfItem(atPath: (path as NSString).resolvingSymlinksInPath)
        return "\(a[.size] as? Int64 ?? -1) \((a[.modificationDate] as? Date)?.timeIntervalSince1970 ?? 0)"
    }

    private func one(_ p: Piece) async throws {
        let started: @Sendable (pid_t) -> Void = { pid in Task { @MainActor in self.pid = pid } }
        defer { pid = 0 }
        if isUpload {
            // Reprise seulement si le fichier du Mac est resté le même.
            guard try Self.version(local: p.source) == p.version else { replan(p); throw CommandError("« \((p.source as NSString).lastPathComponent) » a changé pendant l'envoi. Reprenez pour envoyer la nouvelle version.") }
            let there = try await remote(p.target)
            if partial != next { created = there == nil }
            let resume = partial == next && fs.resumes.put && there.map { $0.size > 0 && $0.size < p.size } == true
            if !(partial == next && p.size > 0 && there?.size == p.size && fs.resumes.put) {
                partial = next
                try await ProcessProbe.$started.withValue(started) { if resume { try await fs.resumePut(p.source, p.target) } else { try await fs.put(p.source, p.target) } }
            }
            if let after = try await remote(p.target), after.size != p.size { throw CommandError("Transfert incomplet : \(after.size) octets arrivés sur \(p.size). Reprenez pour continuer.") }
        } else {
            let part = part(p); var have = localSize(part) ?? 0
            var resume = partial == next && fs.resumes.get && have > 0
            if resume, let now = try await remote(p.source), "\(now.size) \(now.date)" != p.version { resume = false }
            // Après une coupure, sftp peut avoir écrit des blocs dans le désordre : on reprend un peu avant la fin.
            if resume, fs.overlap > 0 { have = max(0, have - fs.overlap); truncate(part, off_t(have)); resume = have > 0 }
            partial = next
            try await ProcessProbe.$started.withValue(started) { if resume { try await fs.resumeGet(p.source, part) } else { try await fs.get(p.source, part) } }
            // Un journal peut grossir pendant la lecture ; plus court, il manque quelque chose.
            guard let size = localSize(part), size >= p.size || file?.isLink == true else { throw CommandError("Transfert incomplet. Reprenez pour continuer.") }
            try land(p)
        }
    }
    /// Le fichier local a changé : on repart de sa version actuelle.
    private func replan(_ p: Piece) {
        guard let size = localSize((p.source as NSString).resolvingSymlinksInPath), let v = try? Self.version(local: p.source) else { return }
        pieces?[next] = Piece(source: p.source, target: p.target, size: size, version: v); partial = nil
        total = pieces?.reduce(0) { $0 + $1.size }
    }

    private func plan() async throws -> [Piece] {
        var out: [Piece] = []
        let target = Mux.join(destination, name)
        if let file {
            func walk(_ f: RemoteFile, _ from: String, _ to: String) async throws {
                try Task.checkCancellation()
                guard f.isDirectory else { out.append(Piece(source: from, target: to, size: f.size, version: "\(f.size) \(f.date)")); return }
                try FileManager.default.createDirectory(atPath: to, withIntermediateDirectories: true)
                for c in try await fs.list(from).files where !c.isLink && c.name != "." && c.name != ".." { try await walk(c, Mux.join(from, c.name), Mux.join(to, c.name)) }
            }
            try await walk(file, source, target)
        } else {
            func walk(_ from: String, _ to: String, top: Bool) async throws {
                try Task.checkCancellation()
                var dir: ObjCBool = false
                guard FileManager.default.fileExists(atPath: from, isDirectory: &dir) else { if top { throw CommandError("Fichier introuvable : \(from)") }; return }
                let link = (try? FileManager.default.attributesOfItem(atPath: from)[.type] as? FileAttributeType) == .typeSymbolicLink
                if !dir.boolValue { out.append(Piece(source: from, target: to, size: localSize((from as NSString).resolvingSymlinksInPath) ?? 0, version: try Self.version(local: from))); return }
                if link && !top { return }      // un lien vers un dossier peut boucler
                try? await fs.makeFolder(to)    // existe peut-être déjà
                for c in try FileManager.default.contentsOfDirectory(atPath: from).sorted() { try await walk(Mux.join(from, c), Mux.join(to, c), top: false) }
            }
            try await walk(source, target, top: true)
        }
        return out
    }

    private func measure() async {
        var last = done, since = Date.now
        while !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(400))
            if Task.isCancelled { return }
            guard let pieces, next < pieces.count else { continue }
            let p = pieces[next], value = isUpload ? (pid > 0 ? readOffset(of: pid, in: p.source) : nil) : localSize(part(p))
            if let value, pid > 0 { done = finished + min(value, p.size) }
            let now = Date.now, dt = now.timeIntervalSince(since)
            if dt > 0 { let v = max(0, Double(done - last)) / dt; speed = speed == 0 ? v : speed * 0.7 + v * 0.3 }
            last = done; since = now
        }
    }
}

/// File d'attente d'un onglet : un transfert à la fois, dans l'ordre.
// shortcut: un seul transfert à la fois par onglet, en lancer deux si les liaisons rapides restent sous-employées.
@MainActor @Observable public final class TransferQueue {
    public private(set) var items: [Transfer] = []
    @ObservationIgnored public var finished: (Transfer) -> Void = { _ in }
    @ObservationIgnored private var loop: Task<Void, Never>?
    public init() {}
    public var active: [Transfer] { items.filter { !$0.isFinished } }

    public func add(_ new: [Transfer]) { items += new; start() }
    public func start() {
        if loop != nil { return }
        loop = Task {
            while let t = items.first(where: { $0.state == .waiting }) { await t.run(); finished(t) }
            loop = nil
        }
    }
    public func clear() { items.removeAll(where: \.isFinished) }
    /// Nouvelle connexion : ce qui a échoué ou attendait passe dessus et reprendra à la demande.
    public func reconnect(_ fs: any RemoteFileSystem) { for t in active { t.fs = fs } }
    public func resumeAll() { active.forEach { $0.retry() }; start() }
    public func abandon() { active.forEach { $0.abandon() } }
}
