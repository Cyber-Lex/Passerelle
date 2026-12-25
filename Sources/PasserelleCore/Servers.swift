import Foundation
import UniformTypeIdentifiers

/// Petits serveurs lancés dans un onglet : fermer l'onglet ou Ctrl+C les arrête. Aucun mot de passe : tout le réseau local y a accès.
/// HTTP : RFC 9110 et 9112, lecture seule. TFTP : RFC 1350, options RFC 2347, 2348 et 2349.
// shortcut: IPv4 seulement et pas de reprise (Range) en HTTP, à ajouter si un client en a besoin.
public final class FileServer: @unchecked Sendable {
    public enum Kind: String, Sendable { case http, tftp }
    static let maxUpload = 1 << 30
    let kind: Kind, root: String, writable: Bool, socket: Int32, port: Int
    private let slots = DispatchSemaphore(value: 64)

    public init(_ kind: Kind, root: String, port: Int, writable: Bool = false) throws {
        guard let real = realpath(root, nil) else { throw CommandError("\(root) : \(String(cString: strerror(errno)))") }
        defer { free(real) }
        self.kind = kind; self.root = String(cString: real); self.writable = writable
        let s = Darwin.socket(AF_INET, kind == .http ? SOCK_STREAM : SOCK_DGRAM, 0)
        var on: Int32 = 1; if kind == .http { setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &on, 4) }
        var a = sockaddr_in(); a.sin_len = UInt8(MemoryLayout<sockaddr_in>.size); a.sin_family = sa_family_t(AF_INET); a.sin_port = in_port_t(port).bigEndian
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let ok = withUnsafeMutablePointer(to: &a) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(s, $0, size) == 0 && (kind == .tftp || listen(s, 32) == 0) && getsockname(s, $0, &size) == 0 } }
        guard ok else { let e = String(cString: strerror(errno)); Darwin.close(s); throw CommandError("Port \(port) : \(e)") }
        socket = s; self.port = Int(in_port_t(bigEndian: a.sin_port))
    }

    /// Rôle « console » : `http|tftp`, dossier, port, `rw` ou `ro`.
    static func console(_ spec: [String]) throws -> Never {
        let kind = Kind(rawValue: spec[0])!, first = Int(spec[2]) ?? 0
        var server: FileServer?
        // Un appareil n'interroge que le port TFTP normal ; en HTTP, le premier port libre convient.
        for p in first...(kind == .http ? first + 9 : first) where server == nil { do { server = try FileServer(kind, root: spec[1], port: p, writable: spec[3] == "rw") } catch { if p == first + 9 || kind == .tftp { throw error } } }
        guard let server else { throw CommandError("Aucun port libre") }
        print("Dossier : \(visible(server.root))\n\(server.writable ? "Lecture, et ajout de nouveaux fichiers" : "Lecture seule"), SANS mot de passe, pour tout le réseau local.")
        for a in addresses() { print(kind == .http ? "http://\(a):\(server.port)/" : "tftp \(a) (port \(server.port))") }
        print("Ctrl+C pour arrêter.\n"); fflush(stdout)
        server.run(); exit(1)
    }
    private static func addresses() -> [String] {
        var list: UnsafeMutablePointer<ifaddrs>?, out: [String] = []; getifaddrs(&list); defer { freeifaddrs(list) }
        var i = list
        while let x = i?.pointee { i = x.ifa_next
            guard let a = x.ifa_addr, a.pointee.sa_family == AF_INET, x.ifa_flags & UInt32(IFF_LOOPBACK) == 0, x.ifa_flags & UInt32(IFF_UP) != 0 else { continue }
            out.append(a.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { String(cString: inet_ntoa($0.pointee.sin_addr)) }) }
        return out.isEmpty ? ["127.0.0.1"] : out
    }

    /// Boucle jusqu'à la fermeture de `socket`.
    func run() {
        signal(SIGPIPE, SIG_IGN)
        var buffer = [UInt8](repeating: 0, count: 2048)
        while true {
            var peer = sockaddr_in(), size = socklen_t(MemoryLayout<sockaddr_in>.size), n = 0
            let fd = withUnsafeMutablePointer(to: &peer) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { p -> Int32 in
                if kind == .http { return accept(socket, p, &size) }
                n = recvfrom(socket, &buffer, buffer.count, 0, p, &size); return n < 0 ? -1 : 0
            } }
            if fd < 0 { if [EINTR, ECONNABORTED, EMFILE, ENFILE].contains(errno) { usleep(10_000); continue }; return }
            let request = Array(buffer[..<n]), who = peer
            slots.wait()
            Thread.detachNewThread { [self] in
                let name = String(cString: inet_ntoa(who.sin_addr))
                if kind == .http { http(fd, name); Darwin.close(fd) } else { tftp(request, who, name) }
                slots.signal()
            }
        }
    }
    /// Un nom venu du réseau ne doit pas pouvoir commander le terminal.
    static func visible(_ s: String) -> String { String(s.unicodeScalars.map { $0.properties.generalCategory == .control || $0.properties.generalCategory == .format ? "?" : Character($0) }) }
    private func log(_ who: String, _ text: String) { print("\(Date.now.formatted(date: .omitted, time: .standard))  \(who)  \(Self.visible(text))"); fflush(stdout) }

    /// Chemin réel d'un nom demandé, ou nil s'il est caché, absent ou hors du dossier partagé, liens compris.
    func resolve(_ name: String) -> String? {
        let parts = name.split(separator: "/")
        guard !name.utf8.contains(0), !parts.contains(where: { $0.hasPrefix(".") }), let r = realpath(([root] + parts.map(String.init)).joined(separator: "/"), nil) else { return nil }
        defer { free(r) }; let real = String(cString: r)
        guard real == root || real.hasPrefix(root == "/" ? "/" : root + "/") else { return nil }
        return real.dropFirst(root.count).split(separator: "/").contains { $0.hasPrefix(".") } ? nil : real
    }
    /// Ouvre un fichier ordinaire ; O_NONBLOCK : un tube ne doit pas bloquer.
    private func openFile(_ path: String) -> (fd: Int32, size: Int)? {
        let fd = open(path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW); var s = stat()
        guard fd >= 0 else { return nil }
        guard fstat(fd, &s) == 0, s.st_mode & S_IFMT == S_IFREG else { Darwin.close(fd); return nil }
        return (fd, Int(s.st_size))
    }

    // MARK: HTTP

    private func http(_ s: Int32, _ who: String) {
        var t = timeval(tv_sec: 15, tv_usec: 0); for o in [SO_RCVTIMEO, SO_SNDTIMEO] { setsockopt(s, SOL_SOCKET, o, &t, socklen_t(MemoryLayout<timeval>.size)) }
        var head: [UInt8] = [], chunk = [UInt8](repeating: 0, count: 4096)
        let end = Array("\r\n\r\n".utf8), limit = Date.now + 15
        while !head.suffix(4100).contains(end) { let n = recv(s, &chunk, chunk.count, 0); if n <= 0 || head.count > 16_384 || Date.now > limit { return }; head += chunk[..<n] }
        let line = String(decoding: head.prefix { $0 != 13 }, as: UTF8.self).split(separator: " ").map(String.init)
        func send(_ d: [UInt8]) -> Bool { var i = 0; while i < d.count { let n = d[i...].withUnsafeBytes { Darwin.send(s, $0.baseAddress, $0.count, 0) }; if n <= 0 { return false }; i += n }; return true }
        func reply(_ status: String, _ type: String, length: Int, extra: String = "") -> Bool {
            log(who, "\(line.prefix(2).joined(separator: " ")) → \(status.prefix(3))")
            return send(Array("HTTP/1.1 \(status)\r\nContent-Type: \(type)\r\nContent-Length: \(length)\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\(extra)\r\n".utf8))
        }
        func text(_ status: String, _ body: String, type: String = "text/plain; charset=utf-8", extra: String = "") { if reply(status, type, length: body.utf8.count, extra: extra), line.first != "HEAD" { _ = send(Array(body.utf8)) } }
        guard line.count == 3, line[2].hasPrefix("HTTP/1.") else { return text("400 Bad Request", "Requête invalide\n") }
        guard ["GET", "HEAD"].contains(line[0]) else { return text("405 Method Not Allowed", "Lecture seule\n", extra: "Allow: GET, HEAD\r\n") }
        guard let path = String(line[1].prefix { $0 != "?" }).removingPercentEncoding, path.hasPrefix("/"), let real = resolve(path) else { return text("404 Not Found", "Introuvable\n") }
        var s1 = stat()
        if stat(real, &s1) == 0, s1.st_mode & S_IFMT == S_IFDIR {
            // Reconstruit à partir des morceaux : « //site » ne doit pas renvoyer ailleurs.
            guard path.hasSuffix("/") else { return text("301 Moved Permanently", "", extra: "Location: /\(path.split(separator: "/").map { Self.encode(String($0)) }.joined(separator: "/"))/\r\n") }
            return text("200 OK", page(real, path), type: "text/html; charset=utf-8")
        }
        guard let f = openFile(real) else { return text("403 Forbidden", "Lecture refusée\n") }
        defer { Darwin.close(f.fd) }
        let mime = UTType(filenameExtension: (real as NSString).pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        guard reply("200 OK", mime.hasPrefix("text/") ? mime + "; charset=utf-8" : mime, length: f.size), line[0] == "GET" else { return }
        var done: off_t = 0
        // `count` à 0 voudrait dire « jusqu'à la fin » ; un fichier qui grandit dépasserait la taille annoncée.
        while done < f.size { var count = off_t(f.size) - done; let r = sendfile(f.fd, s, done, &count, nil, 0); done += count; if count == 0 || (r != 0 && errno != EINTR && errno != EAGAIN) { return } }
    }
    private static func encode(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: .alphanumerics.intersection(.init(charactersIn: "\0"..."\u{7F}")).union(.init(charactersIn: "-._~"))) ?? "" }
    private static func escape(_ s: String) -> String { s.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "<", with: "&lt;").replacingOccurrences(of: ">", with: "&gt;").replacingOccurrences(of: "\"", with: "&quot;") }
    private func page(_ dir: String, _ path: String) -> String {
        let names = ((try? FileManager.default.contentsOfDirectory(atPath: dir)) ?? []).filter { resolve(path + "/" + $0) != nil }.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
        let rows = names.map { n -> String in
            var s = stat(); let d = stat(dir + "/" + n, &s) == 0 && s.st_mode & S_IFMT == S_IFDIR
            return "<li><a href=\"\(Self.encode(n))\(d ? "/" : "")\">\(Self.escape(n))\(d ? "/" : "")</a>\(d ? "" : " — \(Int(s.st_size).formatted(.byteCount(style: .file)))")</li>"
        }.joined(separator: "\n"), title = Self.escape(path)
        return "<!DOCTYPE html><html lang=\"fr\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>\(title)</title><style>:root{color-scheme:light dark}body{font:16px -apple-system,sans-serif;margin:2em}li{margin:.4em 0}</style><h1>\(title)</h1><ul>\(path == "/" ? "" : "<li><a href=\"../\">Dossier parent</a></li>")\n\(rows)</ul></html>"
    }

    // MARK: TFTP

    private func tftp(_ request: [UInt8], _ peer: sockaddr_in, _ who: String) {
        // Chaque transfert a son propre port (RFC 1350, §4).
        let s = Darwin.socket(AF_INET, SOCK_DGRAM, 0); defer { Darwin.close(s) }
        var a = peer; guard withUnsafePointer(to: &a, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(s, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) } }) == 0 else { return }
        var t = timeval(tv_sec: 1, tv_usec: 0); setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &t, socklen_t(MemoryLayout<timeval>.size))
        func word(_ v: Int) -> [UInt8] { [UInt8(v >> 8 & 255), UInt8(v & 255)] }
        func send(_ d: [UInt8]) { _ = Darwin.send(s, d, d.count, 0) }
        let fields = request.dropFirst(2).split(separator: 0, omittingEmptySubsequences: false).map { String(decoding: $0, as: UTF8.self) }
        guard request.count > 4, request[0] == 0, request[1] == 1 || request[1] == 2, fields.count >= 3 else { return }
        let reading = request[1] == 1, name = fields[0]
        func refuse(_ code: Int, _ why: String) { send(word(5) + word(code) + Array(why.utf8) + [0]); log(who, "\(reading ? "lecture" : "envoi") de \(name) refusé : \(why)") }
        guard fields[1].lowercased() == "octet" else { return refuse(4, "mode binaire (octet) seulement") }

        var block = 512, options: [UInt8] = [], file: (fd: Int32, size: Int) = (-1, 0), target = "", part = ""
        if reading {
            guard let p = resolve(name), let f = openFile(p) else { return refuse(1, "fichier introuvable") }
            file = f
        } else {
            guard writable else { return refuse(2, "serveur en lecture seule") }
            let parts = name.split(separator: "/").map(String.init)
            guard let last = parts.last, !last.hasPrefix("."), !name.utf8.contains(0), let dir = resolve(parts.dropLast().joined(separator: "/")) else { return refuse(2, "nom refusé") }
            target = dir + "/" + last; part = dir + "/.passerelle-" + UUID().uuidString
            var st = stat(); guard lstat(target, &st) != 0 else { return refuse(6, "le fichier existe déjà") }
            file.fd = open(part, O_CREAT | O_EXCL | O_WRONLY, 0o644); guard file.fd >= 0 else { return refuse(2, "écriture refusée") }
        }
        defer { Darwin.close(file.fd); if !part.isEmpty { unlink(part) } }
        for i in stride(from: 2, to: fields.count - 1, by: 2) {
            switch (fields[i].lowercased(), Int(fields[i + 1])) {
            // 1468 : tient dans une trame Ethernet sans découpage.
            case ("blksize", let v?) where v >= 8: block = min(v, 1468); options += Array("blksize".utf8) + [0] + Array("\(block)".utf8) + [0]
            case ("tsize", let v?): if !reading, v > Self.maxUpload { return refuse(3, "fichier trop gros") }; options += Array("tsize".utf8) + [0] + Array("\(reading ? file.size : v)".utf8) + [0]
            default: break
            }
        }
        /// Envoie `packet` jusqu'à recevoir le type et le numéro attendus.
        func exchange(_ packet: [UInt8], _ op: UInt8, _ n: Int) -> [UInt8]? {
            var buffer = [UInt8](repeating: 0, count: block + 4)
            for _ in 0..<6 {
                send(packet); let limit = Date.now + 1
                while Date.now < limit {
                    let c = recv(s, &buffer, buffer.count, 0)
                    if c < 0 { if errno == EAGAIN || errno == EINTR { break }; return nil }
                    if c >= 4, buffer[1] == 5 { return nil }
                    if c >= 4, buffer[1] == op, Int(buffer[2]) << 8 | Int(buffer[3]) == n & 0xFFFF { return Array(buffer[4..<c]) }
                }
            }
            return nil
        }
        let oack = word(6) + options; var n = 1, total = 0
        func lost() { log(who, "\(reading ? "lecture" : "envoi") de \(name) interrompu après \(total) octets") }
        if reading {
            if !options.isEmpty, exchange(oack, 4, 0) == nil { return lost() }
            var data = [UInt8](repeating: 0, count: block)
            while true {
                let c = pread(file.fd, &data, block, off_t(total)); if c < 0 { return refuse(0, "erreur de lecture") }
                guard exchange(word(3) + word(n) + data[..<c], 4, n) != nil else { return lost() }
                total += c; n += 1; if c < block { break }
            }
        } else {
            var ack = options.isEmpty ? word(4) + word(0) : oack
            while true {
                guard let d = exchange(ack, 3, n) else { return lost() }
                total += d.count; guard total <= Self.maxUpload else { return refuse(3, "fichier trop gros") }
                guard d.isEmpty || write(file.fd, d, d.count) == d.count else { return refuse(3, "disque plein") }
                ack = word(4) + word(n)
                if d.count < block { break }
                n += 1
            }
            // Le dernier accusé ne part qu'une fois le fichier en place, sans jamais remplacer un fichier apparu entre-temps.
            guard renamex_np(part, target, UInt32(RENAME_EXCL)) == 0 else { return refuse(6, "le fichier existe déjà") }
            part = ""
            // Attend un peu : si cet accusé se perd, l'appareil renvoie son dernier bloc.
            var buffer = [UInt8](repeating: 0, count: block + 4); send(ack); while recv(s, &buffer, buffer.count, 0) > 0 { send(ack) }
        }
        log(who, "\(reading ? "lecture" : "envoi") de \(name) : \(total) octets")
    }
}
