import Darwin
import Foundation

/// Outils réseau : programmes de macOS lus ligne à ligne, et test de ports par simple connexion.
public enum NetTools {
    /// Le nom part en argument d'un programme : ni option, ni espace, ni caractère de commande.
    public static func host(_ text: String) throws -> String {
        var h = text.trimmingCharacters(in: .whitespaces)
        if h.hasPrefix("["), h.hasSuffix("]") { h = String(h.dropFirst().dropLast()) }
        guard h.range(of: "^[\\p{L}0-9_:][\\p{L}0-9._:%-]*$", options: .regularExpression) != nil, h.count < 254 else { throw CommandError("Nom ou adresse invalide") }
        return h
    }
    public static func isIPv6(_ h: String) -> Bool { h.contains(":") }

    /// Lignes de la sortie, au fil de l'eau. Arrêter de lire arrête le programme.
    public static func lines(_ path: String, _ arguments: [String]) -> AsyncThrowingStream<String, Error> {
        AsyncThrowingStream { c in
            let p = Process(), out = Pipe(); p.executableURL = URL(fileURLWithPath: path); p.arguments = arguments
            p.environment = ["PATH": "/usr/bin:/bin:/sbin:/usr/sbin", "LC_ALL": "C"]
            p.standardInput = FileHandle.nullDevice; p.standardOutput = out; p.standardError = out
            nonisolated(unsafe) var rest = Data()
            out.fileHandleForReading.readabilityHandler = { h in
                let d = h.availableData
                if d.isEmpty { h.readabilityHandler = nil; if !rest.isEmpty { c.yield(String(decoding: rest, as: UTF8.self)) }; c.finish(); return }
                rest += d
                while let i = rest.firstIndex(of: 10) { c.yield(String(decoding: rest[rest.startIndex..<i], as: UTF8.self)); rest = Data(rest[rest.index(after: i)...]) }
            }
            c.onTermination = { _ in if p.isRunning { p.terminate() } }
            do { try p.run() } catch { out.fileHandleForReading.readabilityHandler = nil; c.finish(throwing: error) }
        }
    }

    public static func ping(_ h: String, count: Int) -> (String, [String]) { (isIPv6(h) ? "/sbin/ping6" : "/sbin/ping", ["-c", "\(count)", h]) }
    /// Temps de réponse en millisecondes d'une ligne de ping.
    public static func pingTime(_ line: String) -> (sequence: Int, ms: Double)? {
        guard let s = line.firstMatch(of: #/icmp_seq=(\d+)/#), let t = line.firstMatch(of: #/time=([0-9.]+) ms/#), let n = Int(s.1), let ms = Double(t.1) else { return nil }
        return (n, ms)
    }
    public static func traceroute(_ h: String) -> (String, [String]) { (isIPv6(h) ? "/usr/sbin/traceroute6" : "/usr/sbin/traceroute", ["-q", "1", "-w", "2", "-m", "30", h]) }
    public static func hop(_ line: String) -> (number: Int, name: String, ms: Double?)? {
        guard let m = line.firstMatch(of: #/^\s*(\d+)\s+(.+)$/#), let n = Int(m.1) else { return nil }
        let rest = String(m.2)
        guard let t = rest.firstMatch(of: #/^(.*?)\s+([0-9.]+) ms/#) else { return (n, "aucune réponse", nil) }
        return (n, String(t.1), Double(t.2))
    }

    public struct DNSRecord: Identifiable, Hashable, Sendable { public let id = UUID(); public let name: String, ttl: String, type: String, value: String }
    public static func dns(_ h: String) async throws -> [DNSRecord] {
        var v4 = in_addr(), v6 = in6_addr()
        let reverse = inet_pton(AF_INET, h, &v4) == 1 || inet_pton(AF_INET6, h, &v6) == 1
        let query = reverse ? ["-x", h] : ["A", "AAAA", "CNAME", "MX", "NS", "TXT"].flatMap { [h, $0] }
        let out = try await runProcess("/usr/bin/dig", ["+noall", "+answer", "+time=3", "+tries=1"] + query)
        var seen = Set<String>()
        return out.split(whereSeparator: \.isNewline).compactMap { l in
            let f = l.split(maxSplits: 4, whereSeparator: \.isWhitespace).map(String.init)
            guard f.count == 5, !l.hasPrefix(";"), seen.insert(f[0] + f[3] + f[4]).inserted else { return nil }
            return DNSRecord(name: f[0], ttl: f[1], type: f[3], value: f[4])
        }
    }

    /// « 22, 80, 8000-8010 »
    public static func ports(_ text: String) throws -> [Int] {
        var out: [Int] = []
        for p in text.split(whereSeparator: { ", ;".contains($0) }) {
            let b = p.split(separator: "-", omittingEmptySubsequences: false).map { Int($0) ?? 0 }
            guard let a = b.first, let z = b.last, b.count <= 2, (1...65535).contains(a), (1...65535).contains(z), a <= z else { throw CommandError("Ports attendus : 22, 80, 8000-8010") }
            out += a...z
            if out.count > 1024 { throw CommandError("1024 ports au plus à la fois") }
        }
        if out.isEmpty { throw CommandError("Indiquez au moins un port") }
        return Array(Set(out)).sorted()
    }
    public enum PortState: String, Sendable { case open = "Ouvert", closed = "Fermé", silent = "Sans réponse" }
    /// Une connexion TCP ordinaire, aussitôt refermée.
    public static func test(_ h: String, port: Int, seconds: Double = 2) async throws -> PortState {
        try await Task.detached {
            var hints = addrinfo(), list: UnsafeMutablePointer<addrinfo>?; hints.ai_socktype = SOCK_STREAM
            let e = getaddrinfo(h, "\(port)", &hints, &list); guard e == 0, let a = list else { throw CommandError("Nom introuvable : \(h)") }
            defer { freeaddrinfo(list) }
            // IPv6 peut être annoncé sans être joignable : on essaie chaque adresse.
            var result = PortState.silent, next: UnsafeMutablePointer<addrinfo>? = a
            while let i = next {
                next = i.pointee.ai_next
                let fd = socket(i.pointee.ai_family, SOCK_STREAM, 0); guard fd >= 0 else { continue }; defer { close(fd) }
                _ = fcntl(fd, F_SETFL, O_NONBLOCK)
                var code: Int32 = 0
                if connect(fd, i.pointee.ai_addr, i.pointee.ai_addrlen) != 0 {
                    code = errno
                    if code == EINPROGRESS {
                        var p = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0), n = socklen_t(4)
                        code = poll(&p, 1, Int32(seconds * 1000)) == 1 ? 0 : ETIMEDOUT
                        if code == 0 { getsockopt(fd, SOL_SOCKET, SO_ERROR, &code, &n) }
                    }
                }
                if code == 0 { return .open }
                if code == ECONNREFUSED { result = .closed }
            }
            return result
        }.value
    }
}
