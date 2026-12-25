import Foundation

public enum SessionKind: String, Codable, CaseIterable, Identifiable {
    case ssh, telnet, mosh, rdp, vnc, ftp, sftp, s3, serial, shell, web
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .ssh: "SSH"
        case .rdp: "RDP"
        case .vnc: "VNC"
        case .serial: "Série"
        case .shell: "Shell"
        case .telnet: "Telnet"
        case .mosh: "Mosh"
        case .ftp: "FTP"
        case .sftp: "SFTP"
        case .s3: "S3"
        case .web: "Web"
        }
    }
    public var defaultPort: Int? {
        switch self { case .ssh: 22; case .rdp: 3389; case .vnc: 5900; case .telnet: 23; case .mosh, .sftp: 22; case .ftp: 21; default: nil }
    }
    /// S'appuie sur ssh : mêmes réglages de clé, de rebond et de protocole.
    public var usesSSH: Bool { self == .ssh || self == .sftp }
}

public struct Tunnel: Codable, Hashable, Identifiable {
    public enum Kind: String, Codable, CaseIterable { case local = "L", remote = "R", dynamic = "D" }
    public var id = UUID()
    public var kind = Kind.local
    public var listenPort = 8080
    public var host = "localhost"
    public var port = 80
    public init() {}
    public init(kind: Kind, listenPort: Int, host: String = "localhost", port: Int = 80) {
        self.kind = kind; self.listenPort = listenPort; self.host = host; self.port = port
    }
    public var argument: String {
        kind == .dynamic ? "\(listenPort)" : "\(listenPort):\(bracket(host)):\(port)"
    }
    func validate() throws {
        try checkPort(listenPort)
        if kind != .dynamic {
            if host.isEmpty { throw InvalidSession("Destination de tunnel manquante") }
            try checkToken(host, "Destination de tunnel"); try checkPort(port)
        }
    }
}

public enum ProxyKind: String, Codable, CaseIterable { case none = "Aucun", http = "HTTP", socks4 = "SOCKS4", socks5 = "SOCKS5" }
public enum RDPAudio: String, Codable, CaseIterable { case none = "Aucun son", local = "Jouer sur ce Mac", remote = "Laisser sur le serveur" }

public struct InvalidSession: LocalizedError {
    public let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

private func hasControl(_ s: String) -> Bool { s.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) } }
/// Refuse tout ce que ssh ou FreeRDP pourrait lire comme une option ou plusieurs arguments.
private func checkToken(_ value: String, _ label: String) throws {
    if value.hasPrefix("-") || hasControl(value) || value.contains(where: \.isWhitespace) {
        throw InvalidSession("\(label) invalide : « \(value) »")
    }
}
private func checkPort(_ p: Int) throws { if !(1...65535).contains(p) { throw InvalidSession("Port invalide : \(p)") } }
private func bracket(_ host: String) -> String { host.contains(":") ? "[\(host)]" : host }

public struct Session: Codable, Hashable, Identifiable {
    public var id = UUID()
    public var name = ""
    public var folder = ""
    public var comment = ""
    public var color = ""
    public var icon = ""                  // vide = icône du type de session
    public var kind = SessionKind.ssh
    public var host = ""
    public var port: Int?
    public var user = ""
    public var savedPassword = false      // le mot de passe lui-même est dans le Trousseau
    public var log = false
    // Réseau
    public var jumpHosts = ""
    public var proxy = ProxyKind.none
    public var proxyHost = ""
    public var proxyPort = 1080
    public var tunnels: [Tunnel] = []
    // SSH
    public var keyPath = ""
    public var certificatePath = ""
    public var command = ""
    public var keepOpen = false
    public var x11 = false
    public var compression = false
    public var agent = true
    public var agentForwarding = false
    public var browser = true
    public var followFolder = true
    public var keepAlive = 60
    public var ciphers = ""
    public var kex = ""
    public var hostKeys = ""
    // Série
    public var device = ""
    public var baud = 115_200
    public var dataBits = 8
    public var stopBits = 1
    public var parity = Parity.none
    public var flow = FlowControl.none
    // FTP et S3
    public var tls = true
    public var region = ""
    // VNC
    public var viewOnly = false
    // RDP
    public var resolution = ""            // vide = suivre la taille de l'onglet
    public var zoom = 0                   // 0 = comme l'écran
    public var admin = false
    public var clipboard = true
    public var driveFolder = ""
    public var audio = RDPAudio.none
    public var reconnect = true
    public var nla = true
    public var wallpaper = true
    public var smoothFonts = true
    public var program = ""
    public var gateway = ""
    public var gatewayUser = ""

    public init() {}

    // Champs absents = valeur par défaut, pour relire les fichiers d'anciennes versions.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        func get<T: Decodable>(_ key: CodingKeys, _ v: inout T) throws { v = try c.decodeIfPresent(T.self, forKey: key) ?? v }
        try get(.id, &id); try get(.name, &name); try get(.folder, &folder); try get(.comment, &comment); try get(.color, &color); try get(.icon, &icon)
        try get(.kind, &kind); try get(.host, &host); port = try c.decodeIfPresent(Int.self, forKey: .port)
        try get(.user, &user); try get(.savedPassword, &savedPassword); try get(.log, &log)
        try get(.jumpHosts, &jumpHosts); try get(.proxy, &proxy); try get(.proxyHost, &proxyHost); try get(.proxyPort, &proxyPort); try get(.tunnels, &tunnels)
        try get(.keyPath, &keyPath); try get(.certificatePath, &certificatePath); try get(.command, &command); try get(.keepOpen, &keepOpen)
        try get(.x11, &x11); try get(.compression, &compression); try get(.agent, &agent); try get(.agentForwarding, &agentForwarding)
        try get(.browser, &browser); try get(.followFolder, &followFolder); try get(.keepAlive, &keepAlive)
        try get(.ciphers, &ciphers); try get(.kex, &kex); try get(.hostKeys, &hostKeys)
        try get(.device, &device); try get(.baud, &baud)
        try get(.dataBits, &dataBits); try get(.stopBits, &stopBits); try get(.parity, &parity); try get(.flow, &flow)
        try get(.tls, &tls); try get(.region, &region); try get(.viewOnly, &viewOnly)
        try get(.resolution, &resolution); try get(.zoom, &zoom); try get(.admin, &admin); try get(.clipboard, &clipboard)
        try get(.driveFolder, &driveFolder); try get(.audio, &audio); try get(.reconnect, &reconnect); try get(.nla, &nla)
        try get(.wallpaper, &wallpaper); try get(.smoothFonts, &smoothFonts); try get(.program, &program)
        try get(.gateway, &gateway); try get(.gatewayUser, &gatewayUser)
    }

    public var title: String { name.isEmpty ? (host.isEmpty ? kind.label : host) : name }
    /// Une passerelle SSH ouvre un tunnel avant RDP ou VNC.
    public var usesSSHGateway: Bool { (kind == .rdp || kind == .vnc || kind == .telnet) && !jumpHosts.isEmpty }

    public func validate() throws {
        switch kind {
        case .shell: return
        case .serial:
            guard device.hasPrefix("/dev/cu."), !device.contains("..") else { throw InvalidSession("Choisissez un port série") }
            try checkToken(device, "Port série")
        case .web: _ = try webURL()
        case .s3:
            if user.isEmpty { throw InvalidSession("La clé d'accès est obligatoire") }
            try checkToken(host, "Point d'accès"); try checkToken(user, "Clé d'accès"); try checkToken(region, "Région"); if let port { try checkPort(port) }
        case .ftp:
            if host.isEmpty { throw InvalidSession("L'hôte est obligatoire") }
            try checkToken(host, "Hôte"); try checkToken(user, "Utilisateur"); if let port { try checkPort(port) }
            // curl sépare l'utilisateur du mot de passe au premier « : ».
            if user.contains(":") { throw InvalidSession("Le nom d'utilisateur ne peut pas contenir « : »") }
        case .ssh, .sftp, .mosh, .telnet, .rdp, .vnc:
            if host.isEmpty { throw InvalidSession("L'hôte est obligatoire") }
            try checkToken(host, "Hôte"); try checkToken(jumpHosts, "Rebond")
            if let port { try checkPort(port) }
            if kind == .rdp {
                // Un nom Windows peut contenir des espaces, mais jamais de saut de ligne.
                for v in [user, gatewayUser, program] where hasControl(v) { throw InvalidSession("Caractère interdit dans les réglages RDP") }
                try checkToken(gateway, "Passerelle RDP")
                if !resolution.isEmpty, resolution.range(of: "^[1-9][0-9]{2,3}x[1-9][0-9]{2,3}$", options: .regularExpression) == nil { throw InvalidSession("Résolution invalide") }
                if driveFolder.contains(",") || hasControl(driveFolder) { throw InvalidSession("Le dossier partagé ne peut pas contenir de virgule") }
            } else { try checkToken(user, "Utilisateur") }
            for (v, l) in [(ciphers, "Chiffrements"), (kex, "Échange de clés"), (hostKeys, "Clés d'hôte")] { try checkToken(v, l) }
            if proxy != .none {
                // Cette valeur passe par un shell (ProxyCommand) : liste blanche stricte.
                guard proxyHost.range(of: "^[A-Za-z0-9][A-Za-z0-9._-]*$", options: .regularExpression) != nil else { throw InvalidSession("Hôte du proxy invalide") }
                try checkPort(proxyPort)
                if kind.usesSSH, !jumpHosts.isEmpty { throw InvalidSession("Choisissez un proxy ou des rebonds, pas les deux") }
            }
            try tunnels.forEach { try $0.validate() }
        }
    }

    private func commonSSH(_ controlPath: String) -> [String] {
        var a = ["-o", "ControlMaster=yes", "-o", "ControlPersist=no",
                 "-o", "ControlPath=\(Mux.escape(controlPath))", "-o", "ServerAliveInterval=\(max(0, keepAlive))"]
        if !keyPath.isEmpty { a += ["-i", (keyPath as NSString).expandingTildeInPath] }
        if !certificatePath.isEmpty { a += ["-o", "CertificateFile=\"\(Mux.escape((certificatePath as NSString).expandingTildeInPath))\""] }
        if !agent { a += ["-o", "IdentityAgent=none"] }
        if !ciphers.isEmpty { a += ["-o", "Ciphers=\(ciphers)"] }
        if !kex.isEmpty { a += ["-o", "KexAlgorithms=\(kex)"] }
        if !hostKeys.isEmpty { a += ["-o", "HostKeyAlgorithms=\(hostKeys)"] }
        if proxy != .none {
            let v = proxy == .http ? "connect" : proxy == .socks4 ? "4" : "5"
            a += ["-o", "ProxyCommand=/usr/bin/nc -X \(v) -x \(proxyHost):\(proxyPort) %h %p"]
        }
        return a
    }

    /// `xauth` : programme qui donne à ssh le jeton de l'écran X11.
    public func sshArguments(controlPath: String, xauth: String? = nil) throws -> [String] {
        try validate()
        var a = commonSSH(controlPath)
        if let port { a += ["-p", "\(port)"] }
        if !jumpHosts.isEmpty { a += ["-J", jumpHosts] }
        if x11 { a.append("-Y"); if let xauth { a += ["-o", "XAuthLocation=\"\(xauth)\""] } }
        if compression { a.append("-C") }
        if agentForwarding { a.append("-A") }
        if kind == .sftp { return a + ["-N", "--", user.isEmpty ? host : "\(user)@\(host)"] }
        for t in tunnels { a += ["-\(t.kind.rawValue)", t.argument] }
        if !command.isEmpty { a.append("-t") }
        a += ["--", user.isEmpty ? host : "\(user)@\(host)"]
        if !command.isEmpty { a.append(keepOpen ? command + "; exec \"$SHELL\" -l" : command) }
        return a
    }

    /// Tunnel vers l'hôte RDP ou VNC : le dernier rebond est la machine SSH à joindre.
    public func gatewayArguments(controlPath: String, localPort: Int) throws -> [String] {
        try validate()
        var hops = jumpHosts.split(separator: ",").map(String.init)
        guard let last = hops.popLast(), !last.hasPrefix("-") else { throw InvalidSession("Rebond invalide") }
        var a = commonSSH(controlPath) + ["-N", "-o", "ExitOnForwardFailure=yes",
                                         "-L", "127.0.0.1:\(localPort):\(bracket(host)):\(port ?? kind.defaultPort ?? 0)"]
        if !hops.isEmpty { a += ["-J", hops.joined(separator: ",")] }
        return a + ["--", last.contains("://") ? last : "ssh://\(last)"]
    }

    /// Options FreeRDP. Le mot de passe n'y figure jamais.
    public func rdpArguments(width: Int, height: Int, scale: Int, through localPort: Int? = nil) throws -> [String] {
        try validate()
        let fixed = resolution.split(separator: "x").compactMap { Int($0) }
        let (w, h) = fixed.count == 2 ? (fixed[0], fixed[1]) : (min(max(width, 640), 8192) & ~1, min(max(height, 480), 8192))
        var a = ["/v:" + (localPort.map { "127.0.0.1:\($0)" } ?? "\(bracket(host)):\(port ?? 3389)"), "/size:\(w)x\(h)", "/bpp:32", "/gfx", "/rfx", "/network:auto"]
        // Sans ce nom, celui du certificat serait comparé à 127.0.0.1.
        if localPort != nil { a.append("/cert:name:\(host)") }
        if fixed.isEmpty { a += ["/dynamic-resolution", "/scale-desktop:\(min(max(zoom > 0 ? zoom : scale, 100), 500))"] }
        if !user.isEmpty { a.append("/u:\(user)") }
        a.append(clipboard ? "+clipboard" : "-clipboard")
        if admin { a.append("/admin") }
        if !driveFolder.isEmpty { a.append("/drive:Mac,\((driveFolder as NSString).expandingTildeInPath)") }
        switch audio { case .local: a.append("/sound:sys:mac"); case .remote: a.append("/audio-mode:1"); case .none: a.append("/audio-mode:2") }
        if reconnect { a += ["+auto-reconnect", "/auto-reconnect-max-retries:5"] }
        if !nla { a.append("/sec:nla:off,ext:off") }
        a += [wallpaper ? "+wallpaper" : "-wallpaper", smoothFonts ? "+fonts" : "-fonts"]
        if !program.isEmpty { a.append("/shell:\(program)") }
        if !gateway.isEmpty { a.append("/gateway:g:\(gateway)" + (gatewayUser.isEmpty ? "" : ",u:\(gatewayUser)")) }
        return a
    }

    /// Arguments du rôle « console » de l'application (Telnet, série).
    public func consoleArguments(through localPort: Int? = nil) throws -> [String] {
        try validate()
        if kind == .serial { return ["serial", device, "\(baud)", "\(dataBits)", parity.rawValue, "\(stopBits)", flow.rawValue] }
        return ["telnet", localPort == nil ? host : "127.0.0.1", "\(localPort ?? port ?? 23)"]
    }

    /// mosh découpe « --ssh » comme le ferait un shell.
    public func moshArguments(locale: String = "en_US.UTF-8") throws -> [String] {
        try validate()
        // mosh-server refuse de démarrer sans UTF-8 : si le serveur n'a ni le sien ni la langue du Mac, on prend C.UTF-8 quand il existe.
        let wanted = Mux.shellQuote(locale)
        let script = """
        u() { [ "$(locale charmap 2>/dev/null)" = UTF-8 ]; }; u || (export LC_ALL=\(wanted); u) || { locale -a 2>/dev/null | grep -qi '^c[.]utf-*8$' && export LC_ALL=C.UTF-8; }; exec mosh-server "$@"
        """
        var ssh = ["ssh", "-p", "\(port ?? 22)"]
        if !keyPath.isEmpty { ssh += ["-i", (keyPath as NSString).expandingTildeInPath] }
        return ["--ssh=" + ssh.map(Mux.shellQuote).joined(separator: " "), "--server=sh -c \(Mux.shellQuote(script)) mosh", "--", user.isEmpty ? host : "\(user)@\(host)"] + (command.isEmpty ? [] : ["sh", "-c", command])
    }

    public func webURL() throws -> URL {
        let text = host.contains("://") ? host : "https://" + host
        guard !host.isEmpty, let u = URL(string: text), ["http", "https"].contains(u.scheme?.lowercased()), u.host() != nil else { throw InvalidSession("Adresse web invalide") }
        return u
    }

    /// Vrai seulement si `prompt` demande le mot de passe de cette machine, et pas celui d'un rebond ou d'une clé.
    public static func isPasswordPrompt(_ prompt: String, user: String, host: String) -> Bool {
        let p = prompt.trimmingCharacters(in: .whitespaces)
        if user.isEmpty || host.isEmpty { return false }
        return p == "\(user)@\(host)'s password:" || p == "(\(user)@\(host)) Password:" || p == "(\(user)@\(host)) Password for \(user)@\(host):"
    }
}

public struct Macro: Codable, Hashable, Identifiable {
    public var id = UUID()
    public var name: String
    public var text: String
    public init(name: String, text: String) { self.name = name; self.text = text }
}

/// Liste dans un fichier JSON lisible par l'utilisateur seul. Aucun mot de passe n'y est stocké.
public struct JSONStore<Item: Codable> {
    public let url: URL
    /// Dossier des copies faites avant chaque modification ; nil : aucune copie.
    public let backups: URL?
    public init(url: URL, backups: URL? = nil) { self.url = url; self.backups = backups }

    /// Copie l'ancien fichier, même illisible. Une copie impossible arrête l'enregistrement : on n'écrase rien sans filet.
    private func backup(to dir: URL, unless new: Data) throws {
        guard let old = try? Data(contentsOf: url), old != new else { return }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.dateFormat = "yyyy-MM-dd HH.mm.ss.SSS"
        let stem = url.deletingPathExtension().lastPathComponent, copy = dir.appending(path: "\(stem) \(f.string(from: .now)).json")
        try old.write(to: copy, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: copy.path)
        let names = ((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []).filter { $0.range(of: "^\(stem) [0-9]{4}-[0-9]{2}-[0-9]{2} [0-9.]{12}[.]json$", options: .regularExpression) != nil }
        for n in Self.expired(names, prefix: stem.count + 11) { try? FileManager.default.removeItem(at: dir.appending(path: n)) }
    }
    /// À effacer : tout sauf les 30 dernières copies et la première de chacun des 30 derniers jours. `prefix` : longueur de « nom AAAA-MM-JJ ».
    static func expired(_ names: [String], prefix: Int) -> [String] {
        let all = names.sorted(), days = Dictionary(grouping: all) { $0.prefix(prefix) }
        let kept = Set(all.suffix(30)).union(days.keys.sorted().suffix(30).compactMap { days[$0]?.first })
        return all.filter { !kept.contains($0) }
    }

    public func load() throws -> [Item] {
        guard FileManager.default.fileExists(atPath: url.path) else { return [] }
        return try JSONDecoder().decode([Item].self, from: Data(contentsOf: url))
    }

    public func save(_ items: [Item]) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let e = JSONEncoder(); e.outputFormatting = [.prettyPrinted, .sortedKeys]
        let new = try e.encode(items)
        if let backups { try backup(to: backups, unless: new) }
        try new.write(to: url, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }
}
