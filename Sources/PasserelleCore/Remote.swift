import Foundation

public struct CommandError: LocalizedError {
    public let errorDescription: String?
    public init(_ message: String) { errorDescription = message }
}

/// `marker` : échec aussi quand ce texte apparaît parmi les erreurs, malgré un code de retour nul.
public func runProcess(_ path: String, _ arguments: [String], input: String = "", failIf marker: String? = nil) async throws -> String {
    let p = Process(), stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
    p.executableURL = URL(fileURLWithPath: path)
    p.arguments = arguments
    // sftp échappe les noms accentués si la locale n'est pas UTF-8.
    p.environment = ProcessInfo.processInfo.environment.merging(["LC_ALL": "en_US.UTF-8"]) { $1 }
    p.standardInput = stdin; p.standardOutput = stdout; p.standardError = stderr
    // waitUntilExit() peut se bloquer indéfiniment dans une tâche Swift : on attend la notification de fin.
    let exited = AsyncStream<Void>.makeStream()
    p.terminationHandler = { _ in exited.continuation.finish() }
    return try await withTaskCancellationHandler {
        try Task.checkCancellation()
        try p.run()
        ProcessProbe.started?(p.processIdentifier)
        // Annulation arrivée entre le contrôle et le lancement.
        if Task.isCancelled { p.terminate() }
        // Un processus déjà terminé ne doit pas tuer l'application par SIGPIPE.
        _ = fcntl(stdin.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        try? stdin.fileHandleForWriting.write(contentsOf: Data(input.utf8))
        try? stdin.fileHandleForWriting.close()
        // Les deux flux sont vidés en parallèle : un tube plein bloquerait le processus.
        async let out = Task.detached { stdout.fileHandleForReading.readDataToEndOfFile() }.value
        async let err = Task.detached { stderr.fileHandleForReading.readDataToEndOfFile() }.value
        let (o, e) = await (out, err)
        for await _ in exited.stream {}
        try Task.checkCancellation()
        let errors = String(decoding: e, as: UTF8.self)
        guard p.terminationStatus == 0, marker.map({ !errors.contains($0) }) ?? true else {
            let m = errors.trimmingCharacters(in: .whitespacesAndNewlines)
            throw CommandError(m.isEmpty ? "Échec (code \(p.terminationStatus))" : m)
        }
        return String(decoding: o, as: UTF8.self)
    } onCancel: { if p.isRunning { p.terminate() } }
}

public struct RemoteFile: Identifiable, Hashable {
    public var id: String { name }
    public let name: String, mode: String, owner: String, size: Int64, date: String
    public private(set) var group = ""
    public var isDirectory: Bool { mode.hasPrefix("d") }
    public var isLink: Bool { mode.hasPrefix("l") }

    /// Ligne « ls -l » : 8 champs, une espace, puis le nom tel quel.
    public init?(line: String) {
        var rest = Substring(line), fields: [String] = []
        for _ in 0..<8 {
            rest = rest.drop { $0 == " " }
            let f = rest.prefix { $0 != " " }
            if f.isEmpty { return nil }
            fields.append(String(f)); rest = rest.dropFirst(f.count)
        }
        guard rest.first == " ", let first = fields[0].first, "-dlbcps".contains(first), fields[0].count >= 10,
              let size = Int64(fields[4]) else { return nil }
        var name = String(rest.dropFirst())
        // « ls » ajoute la cible d'un lien, sftp non.
        if first == "l", let arrow = name.range(of: " -> ") { name = String(name[..<arrow.lowerBound]) }
        self.init(name: name, mode: fields[0], owner: fields[2], size: size, date: fields[5...7].joined(separator: " "))
        group = fields[3]
    }

    /// Format des serveurs FTP Windows : « 12-24-26  10:00AM  <DIR>  nom ».
    public init?(dosLine line: String) {
        let f = line.split(separator: " ", maxSplits: 3, omittingEmptySubsequences: true).map(String.init)
        guard f.count == 4, f[0].range(of: #"^\d\d-\d\d-\d{2,4}$"#, options: .regularExpression) != nil, f[2] == "<DIR>" || Int64(f[2]) != nil else { return nil }
        self.init(name: f[3].trimmingCharacters(in: .whitespaces), mode: f[2] == "<DIR>" ? "d" : "-", owner: "", size: Int64(f[2]) ?? 0, date: f[0] + " " + f[1])
    }

    public init?(name: String, mode: String, owner: String, size: Int64, date: String) {
        // Le nom vient du serveur et sert aussi de nom local : aucun séparateur de chemin accepté.
        guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else { return nil }
        self.name = name; self.mode = mode; self.owner = owner; self.size = size; self.date = date
    }
}

/// Relevé de la machine distante. Les compteurs cumulés (processeur, réseau) se lisent par différence.
public struct HostStats: Equatable {
    public var values: [String: String] = [:]
    var cpuBusy = 0.0, cpuTotal = 0.0, received = 0.0, sent = 0.0
    public var memoryUsed: Double?, memoryTotal: Double?
    public private(set) var cpu: Double?, down: Double?, up: Double?

    static let script = """
    LC_ALL=C; export LC_ALL; echo "host $(hostname)"; echo "users $(who | wc -l)"; echo "disk $(df -Pk / | tail -1)"; uptime
    if [ -r /proc/stat ]; then head -1 /proc/stat; grep -E '^Mem(Total|Available):' /proc/meminfo; echo "up $(cat /proc/uptime)"
    echo "procs $(ls -d /proc/[0-9]* | wc -l)"; echo "fds $(cat /proc/sys/fs/file-nr)"; grep : /proc/net/dev | sed 's/:/ /; s/^ */net /'; else echo "procs $(ps ax | wc -l)"; fi
    """

    public init?(_ text: String, previous: HostStats? = nil, seconds: Double = 0) {
        for line in text.split(whereSeparator: \.isNewline).map(String.init) {
            let w = line.split(whereSeparator: \.isWhitespace).map(String.init)
            if let r = line.range(of: #"load averages?: *"#, options: .regularExpression) {
                values["load"] = line[r.upperBound...].split(whereSeparator: { $0 == " " || $0 == "," }).first.map(String.init)
                continue
            }
            guard w.count > 1, let key = w.first else { continue }
            let n = w.dropFirst().compactMap(Double.init)
            switch key {
            case "host", "users", "procs", "fds": values[key] = w[1]
            case "disk": if w.count > 5 { values[key] = w[5] }
            case "up": if let s = n.first { values[key] = s >= 86400 ? "\(Int(s / 86400)) j" : "\(Int(s / 3600)) h \(Int(s / 60) % 60) min" }
            case "MemTotal:": memoryTotal = n.first.map { $0 * 1024 }
            case "MemAvailable:": if let a = n.first, let t = memoryTotal { memoryUsed = t - a * 1024 }
            case "cpu": if n.count > 4 { cpuTotal = n.prefix(8).reduce(0, +); cpuBusy = cpuTotal - n[3] - n[4] }
            case "net": if w[1] != "lo", w.count > 10, let r = Double(w[2]), let s = Double(w[10]) { received += r; sent += s }
            default: break
            }
        }
        if values["host"] == nil { return nil }
        if let p = previous, seconds > 0 {
            if cpuTotal > p.cpuTotal { cpu = max(0, (cpuBusy - p.cpuBusy) / (cpuTotal - p.cpuTotal)) }
            if received > 0 { down = max(0, received - p.received) / seconds; up = max(0, sent - p.sent) / seconds }
        }
    }
}

/// Opérations sur la connexion SSH déjà authentifiée par le terminal (multiplexage OpenSSH).
/// ProxyCommand=false garantit qu'aucune nouvelle connexion n'est ouverte si le terminal est fermé.
public struct Mux: Sendable {
    public let controlPath: String
    public init(controlPath: String) { self.controlPath = controlPath }

    static func escape(_ path: String) -> String { path.replacingOccurrences(of: "%", with: "%%") }

    var options: [String] {
        ["-F", "/dev/null", "-o", "ControlPath=\(Self.escape(controlPath))", "-o", "ControlMaster=no",
         "-o", "BatchMode=yes", "-o", "ProxyCommand=false"]
    }

    public static func quote(_ path: String) throws -> String {
        if path.contains(where: \.isNewline) || path.contains("\0") { throw CommandError("Nom de fichier non pris en charge") }
        return "\"" + path.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
    }

    public func isReady() async -> Bool {
        guard FileManager.default.fileExists(atPath: controlPath) else { return false }
        return (try? await runProcess("/usr/bin/ssh", options + ["-O", "check", "mux"])) != nil
    }

    @discardableResult
    public func sftp(_ commands: [String]) async throws -> String {
        try await runProcess("/usr/bin/sftp", ["-q"] + options + ["-b", "-", "mux"], input: commands.joined(separator: "\n") + "\n", failIf: "remote readdir(")
    }

    public func list(_ path: String) async throws -> (path: String, files: [RemoteFile]) {
        let out = try await sftp((path.isEmpty ? [] : ["cd \(Self.quote(path))"]) + ["pwd", "ls -la"])
        let lines = out.split(whereSeparator: \.isNewline).map(String.init)
        let prefix = "Remote working directory: "
        guard let cwd = lines.first(where: { $0.hasPrefix(prefix) })?.dropFirst(prefix.count) else {
            throw CommandError("Réponse SFTP inattendue")
        }
        let files = lines.compactMap(RemoteFile.init(line:)).sorted {
            $0.isDirectory != $1.isDirectory ? $0.isDirectory : $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }
        return (String(cwd), files)
    }

    public func stats(previous: HostStats? = nil, seconds: Double = 0) async throws -> HostStats? {
        HostStats(try await runProcess("/usr/bin/ssh", options + ["mux", "sh -c \(Self.shellQuote(HostStats.script))"]), previous: previous, seconds: seconds)
    }
    public static func shellQuote(_ s: String) -> String { "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'" }

    /// Ajoute ou retire un tunnel sur la connexion ouverte.
    public func forward(_ t: Tunnel, cancel: Bool = false) async throws {
        try t.validate()
        _ = try await runProcess("/usr/bin/ssh", options + ["-O", cancel ? "cancel" : "forward", "-\(t.kind.rawValue)", t.argument, "mux"])
    }

    // La cible est le dossier parent : viser un dossier déjà présent créerait « x/x » au lieu de le remplacer.
    public func upload(_ local: [String], to dir: String) throws -> [String] {
        try local.map { "put -r \(try Self.quote($0)) \(try Self.quote(dir))" }
    }
    public func download(_ remote: [String], to dir: String) throws -> [String] {
        try remote.map { "get -r \(try Self.quote($0)) \(try Self.quote(dir))" }
    }

    public static func join(_ dir: String, _ name: String) -> String { dir.hasSuffix("/") ? dir + name : dir + "/" + name }
}
