import CommonCrypto
import Foundation
import zlib

/// Client VNC écrit d'après la RFC 6143 (RFB 3.3 à 3.8), sur un fil dédié et un socket bloquant.
public final class RFBClient: @unchecked Sendable {
    public struct Events: Sendable {
        public var connected: @Sendable (_ name: String) -> Void
        public var frame: @Sendable () -> Void
        /// Pixels BGRA ; largeur nulle : pointeur masqué.
        public var cursor: @Sendable (_ bgra: Data, _ w: Int, _ h: Int, _ x: Int, _ y: Int) -> Void
        public var clipboard: @Sendable (String) -> Void
        /// `needsUser` : authentification d'un Mac. Rend nil pour abandonner.
        public var credentials: @Sendable (_ needsUser: Bool) -> (user: String, password: String)?
        /// Toujours émis en dernier ; nil si la fermeture est voulue.
        public var ended: @Sendable (String?) -> Void
        public init(connected: @escaping @Sendable (String) -> Void, frame: @escaping @Sendable () -> Void, cursor: @escaping @Sendable (Data, Int, Int, Int, Int) -> Void,
                    clipboard: @escaping @Sendable (String) -> Void, credentials: @escaping @Sendable (Bool) -> (user: String, password: String)?, ended: @escaping @Sendable (String?) -> Void) {
            self.connected = connected; self.frame = frame; self.cursor = cursor; self.clipboard = clipboard; self.credentials = credentials; self.ended = ended
        }
    }

    private let events: Events
    private let lock = NSLock(), sending = NSLock()
    private var fd: Int32 = -1, closing = false, live = false
    private var pixels: [UInt8] = [], width = 0, height = 0   // BGRX
    private var input: [UInt8] = [], position = 0
    private var stream = z_stream(), streamOpen = false
    private var clipboard = "", extended = false     // presse-papiers UTF-8 accepté par le serveur

    public init(events: Events) { self.events = events }

    /// Prise Unix du serveur, à la place d'une adresse ; l'écran suit alors la taille demandée par `setSize`.
    public var socketPath: String?

    public func start(host: String, port: Int) {
        let t = Thread { [self] in
            var message: String?
            do { try session(host, port) } catch { message = error.localizedDescription }
            lock.lock(); let quiet = closing; live = false; if fd >= 0 { close(fd); fd = -1 }; lock.unlock()
            if streamOpen { inflateEnd(&stream) }
            events.ended(quiet ? nil : message)
        }
        t.stackSize = 1 << 20; t.start()
    }
    public func stop() { lock.withLock { closing = true; if fd >= 0 { shutdown(fd, SHUT_RDWR) } } }

    /// Copie de l'image : le fil réseau continue d'écrire dans l'original.
    public func snapshot() -> (data: Data, width: Int, height: Int) { lock.withLock { (Data(pixels), width, height) } }

    // MARK: réseau

    private func open(unix path: String) throws {
        var a = sockaddr_un(); a.sun_family = sa_family_t(AF_UNIX)
        guard path.utf8.count < MemoryLayout.size(ofValue: a.sun_path) else { throw CommandError("Chemin de prise trop long") }
        withUnsafeMutableBytes(of: &a.sun_path) { $0.copyBytes(from: path.utf8) }
        let s = socket(AF_UNIX, SOCK_STREAM, 0); var on: Int32 = 1; setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &on, 4); _ = fcntl(s, F_SETFD, FD_CLOEXEC)
        let go = lock.withLock { if closing { return false }; fd = s; return true }
        if !go { close(s); throw CancellationError() }
        guard withUnsafePointer(to: &a, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(s, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }) == 0 else { throw CommandError("Connexion impossible : \(String(cString: strerror(errno)))") }
    }
    private func open(_ host: String, _ port: Int) throws {
        var hints = addrinfo(), list: UnsafeMutablePointer<addrinfo>?
        hints.ai_socktype = SOCK_STREAM
        let e = getaddrinfo(host, "\(port)", &hints, &list)
        guard e == 0 else { throw CommandError("\(host) : \(String(cString: gai_strerror(e)))") }
        defer { freeaddrinfo(list) }
        var a = list, last = ""
        while let i = a?.pointee {
            let s = socket(i.ai_family, i.ai_socktype, i.ai_protocol); var on: Int32 = 1
            setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &on, 4); setsockopt(s, IPPROTO_TCP, TCP_NODELAY, &on, 4); setsockopt(s, SOL_SOCKET, SO_KEEPALIVE, &on, 4)
            // Le socket est connu avant connect() pour que stop() puisse l'interrompre.
            let go = lock.withLock { if closing { return false }; fd = s; return true }
            if !go { close(s); throw CancellationError() }
            if connect(s, i.ai_addr, i.ai_addrlen) == 0 { return }
            last = String(cString: strerror(errno))
            lock.withLock { fd = -1 }; close(s)
            a = i.ai_next
        }
        throw CommandError("Connexion impossible : \(last)")
    }

    private func read(_ n: Int) throws -> ArraySlice<UInt8> {
        while input.count - position < n {
            if position > 0 { input.removeFirst(position); position = 0 }
            var chunk = [UInt8](repeating: 0, count: max(65536, n - input.count))
            let r = recv(fd, &chunk, chunk.count, 0)
            if r < 0, errno == EINTR { continue }
            if r <= 0 { throw CommandError(r == 0 ? "Le serveur a fermé la connexion." : String(cString: strerror(errno))) }
            input.append(contentsOf: chunk[..<r])
        }
        defer { position += n }
        return input[position..<position + n]
    }
    private func u8() throws -> Int { Int(try read(1).first!) }
    private func u16() throws -> Int { try read(2).reduce(0) { $0 << 8 | Int($1) } }
    private func u32() throws -> Int { try read(4).reduce(0) { $0 << 8 | Int($1) } }
    /// Longueur annoncée par le serveur, bornée pour qu'il ne puisse pas épuiser la mémoire.
    private func length(_ limit: Int = 64 << 20) throws -> Int { let n = try u32(); if n > limit { throw CommandError("Réponse VNC démesurée") }; return n }
    private func text() throws -> String { String(decoding: try read(try length(1 << 20)), as: UTF8.self) }

    private func send(_ bytes: [UInt8]) throws {
        try sending.withLock {
            var i = 0
            while i < bytes.count {
                let n = bytes[i...].withUnsafeBytes { Darwin.send(fd, $0.baseAddress, $0.count, 0) }
                if n < 0 { if errno == EINTR { continue }; throw CommandError(String(cString: strerror(errno))) }
                i += n
            }
        }
    }
    private func be16(_ v: Int) -> [UInt8] { [UInt8(v >> 8 & 255), UInt8(v & 255)] }
    private func be32(_ v: Int) -> [UInt8] { be16(v >> 16) + be16(v) }

    // MARK: ouverture

    private func session(_ host: String, _ port: Int) throws {
        if let socketPath { try open(unix: socketPath) } else { try open(host, port) }
        let banner = String(decoding: try read(12), as: UTF8.self)
        guard banner.hasPrefix("RFB "), let major = Int(banner.dropFirst(4).prefix(3)), let minor = Int(banner.dropFirst(8).prefix(3)) else { throw CommandError("Ce serveur ne parle pas VNC.") }
        // Les Mac annoncent 3.889 ; tout ce qui dépasse 3.8 se traite comme 3.8.
        let version = major > 3 || minor >= 8 ? 8 : minor >= 7 ? 7 : 3
        try send(Array("RFB 003.00\(version)\n".utf8))
        var type: Int
        if version == 3 { type = try u32(); if type == 0 { throw CommandError(try text()) } } else {
            let n = try u8()
            if n == 0 { throw CommandError(try text()) }
            let offered = try read(n).map(Int.init)
            // Du plus sûr au moins sûr.
            guard let best = [30, 2, 1].first(where: offered.contains) else { throw CommandError("Aucune authentification commune (types proposés : \(offered.map(String.init).joined(separator: ", "))).") }
            type = best; try send([UInt8(type)])
        }
        switch type {
        case 1: break
        case 2:
            let challenge = Array(try read(16))
            guard let c = events.credentials(false) else { throw CancellationError() }
            try send(try Self.vncResponse(challenge, password: c.password))
        case 30: try macAuthentication()
        default: throw CommandError("Authentification VNC non prise en charge (\(type)).")
        }
        if type != 1 || version == 8, try u32() != 0 { throw CommandError(version == 8 ? try text() : "Mot de passe refusé.") }

        try send([1])   // session partagée
        let w = try u16(), h = try u16(); _ = try read(16)
        try resize(w, h)
        let name = try text()
        // 32 bits, petit-boutiste, rouge décalé de 16 : le BGRX attendu par CoreGraphics.
        try send([0, 0, 0, 0, 32, 24, 0, 1] + be16(255) + be16(255) + be16(255) + [16, 8, 0, 0, 0, 0])
        // ZRLE, Hextile, CopyRect, Raw, pointeur, taille, dernier rectangle, presse-papiers étendu
        let encodings = [16, 5, 1, 0, -239, -223, -224, Int(Int32(bitPattern: 0xC0A1_E5CE))] + (socketPath == nil ? [] : [-308])
        try send([2, 0] + be16(encodings.count) + encodings.flatMap(be32))
        lock.withLock { live = true }
        events.connected(name)
        try request(incremental: false)
        while true { try message() }
    }

    /// Réponse au défi de l'authentification VNC : DES, chaque octet de la clé étant lu bits inversés.
    static func vncResponse(_ challenge: [UInt8], password: String) throws -> [UInt8] {
        let key = (Array(password.data(using: .isoLatin1, allowLossyConversion: true) ?? Data()) + [UInt8](repeating: 0, count: 8)).prefix(8).map { b in (0..<8).reduce(UInt8(0)) { $0 | (b >> $1 & 1) << (7 - $1) } }
        return try crypt(CCAlgorithm(kCCAlgorithmDES), key, challenge)
    }
    private static func crypt(_ algorithm: CCAlgorithm, _ key: [UInt8], _ data: [UInt8]) throws -> [UInt8] {
        var out = [UInt8](repeating: 0, count: data.count), n = 0
        guard CCCrypt(CCOperation(kCCEncrypt), algorithm, CCOptions(kCCOptionECBMode), key, key.count, nil, data, data.count, &out, out.count, &n) == kCCSuccess else { throw CommandError("Chiffrement impossible") }
        return out
    }

    /// Partage d'écran d'un Mac (type 30) : échange Diffie-Hellman, puis identifiants chiffrés en AES-128.
    private func macAuthentication() throws {
        let generator = try u16(), n = try u16()
        guard (64...512).contains(n) else { throw CommandError("Paramètres d'authentification inattendus") }
        let prime = Array(try read(n)), peer = Array(try read(n))
        guard let c = events.credentials(true) else { throw CancellationError() }
        var secret = [UInt8](repeating: 0, count: n); guard SecRandomCopyBytes(kSecRandomDefault, n, &secret) == errSecSuccess else { throw CommandError("Aléa indisponible") }
        let mine = Self.power(be16(generator), secret, prime), shared = Self.power(peer, secret, prime)
        // Imposé par le protocole d'Apple, pas un choix de cette application.
        let key = Array(Insecure.md5(shared))
        func field(_ s: String) -> [UInt8] {
            var f = [UInt8](repeating: 0, count: 64); _ = SecRandomCopyBytes(kSecRandomDefault, 64, &f)
            let b = Array(s.utf8.prefix(63)) + [0]; f.replaceSubrange(0..<b.count, with: b); return f
        }
        try send(try Self.crypt(CCAlgorithm(kCCAlgorithmAES), key, field(c.user) + field(c.password)) + mine)
    }
    private enum Insecure { static func md5(_ d: [UInt8]) -> [UInt8] { var o = [UInt8](repeating: 0, count: 16); CC_MD5(d, CC_LONG(d.count), &o); return o } }

    /// base^exponent mod modulus, nombres gros-boutistes. Doublement et addition, sans division.
    static func power(_ base: [UInt8], _ exponent: [UInt8], _ modulus: [UInt8]) -> [UInt8] {
        let words = (modulus.count + 7) / 8
        func load(_ b: [UInt8]) -> [UInt64] {
            var out = [UInt64](repeating: 0, count: words)
            for (i, v) in b.reversed().enumerated() where i / 8 < words { out[i / 8] |= UInt64(v) << UInt64(i % 8 * 8) }
            return out
        }
        let m = load(modulus)
        func reduce(_ a: inout [UInt64], _ carry: Bool) {
            if !carry { for i in stride(from: words - 1, through: 0, by: -1) where a[i] != m[i] { if a[i] < m[i] { return }; break } }
            var borrow: UInt64 = 0
            for i in 0..<words { let (x, o1) = a[i].subtractingReportingOverflow(m[i]), (y, o2) = x.subtractingReportingOverflow(borrow); a[i] = y; borrow = o1 || o2 ? 1 : 0 }
        }
        func add(_ a: inout [UInt64], _ b: [UInt64]) {
            var carry: UInt64 = 0
            for i in 0..<words { let (x, o1) = a[i].addingReportingOverflow(b[i]), (y, o2) = x.addingReportingOverflow(carry); a[i] = y; carry = o1 || o2 ? 1 : 0 }
            reduce(&a, carry == 1)
        }
        func multiply(_ a: [UInt64], _ b: [UInt64]) -> [UInt64] {
            var out = [UInt64](repeating: 0, count: words)
            for i in stride(from: words * 64 - 1, through: 0, by: -1) { add(&out, out); if b[i / 64] >> UInt64(i % 64) & 1 == 1 { add(&out, a) } }
            return out
        }
        var b = load(base), out = [UInt64](repeating: 0, count: words); reduce(&b, false); out[0] = 1
        for byte in exponent { for bit in stride(from: 7, through: 0, by: -1) { out = multiply(out, out); if byte >> UInt8(bit) & 1 == 1 { out = multiply(out, b) } } }
        return (0..<modulus.count).map { let i = modulus.count - 1 - $0; return UInt8(out[i / 8] >> UInt64(i % 8 * 8) & 255) }
    }

    // MARK: messages du serveur

    private func request(incremental: Bool) throws { try send([3, incremental ? 1 : 0, 0, 0, 0, 0] + be16(width) + be16(height)) }
    private func resize(_ w: Int, _ h: Int) throws {
        guard (1...16384).contains(w), (1...16384).contains(h) else { throw CommandError("Taille d'écran invalide : \(w) × \(h)") }
        lock.withLock { width = w; height = h; pixels = [UInt8](repeating: 0, count: w * h * 4) }
    }

    private func message() throws {
        switch try u8() {
        case 0:
            _ = try u8(); let count = try u16(); var resized = false
            loop: for _ in 0..<count {
                let x = try u16(), y = try u16(), w = try u16(), h = try u16(), encoding = Int(Int32(truncatingIfNeeded: try u32()))
                switch encoding {
                case -224: break loop
                case -223: try resize(w, h); resized = true
                case -308:      // taille et liste des écrans ; y ≠ 0 : notre demande a été refusée
                    let n = try u8(); _ = try read(3)
                    if let first = n > 0 ? Array(try read(n * 16)).prefix(4) : nil { lock.withLock { screen = Array(first) } }
                    if y == 0, w != width || h != height { try resize(w, h); resized = true }
                    let size = lock.withLock { defer { wanted = nil }; return wanted }
                    if let size { setSize(size.0, size.1) }
                case -239: try cursor(w, h, x, y)
                default:
                    guard x + w <= width, y + h <= height else { throw CommandError("Rectangle hors de l'écran") }
                    if w == 0 || h == 0 { continue }
                    switch encoding {
                    case 0: for row in 0..<h { blit(Array(try read(w * 4)), x, y + row, w, 1) }
                    case 1: copy(from: try u16(), try u16(), x, y, w, h)
                    case 5: try hextile(x, y, w, h)
                    case 16: try zrle(x, y, w, h)
                    default: throw CommandError("Encodage VNC inattendu (\(encoding))")
                    }
                }
            }
            events.frame()
            try request(incremental: !resized)
        case 1: _ = try read(3); _ = try read(try u16() * 6)
        case 2: break   // cloche
        case 3:
            _ = try read(3)
            let n = Int(Int32(truncatingIfNeeded: try u32()))
            guard abs(n) <= 64 << 20 else { throw CommandError("Réponse VNC démesurée") }
            // Longueur négative : message étendu.
            if n < 0 { try extendedClipboard(Array(try read(-n))) }
            else { events.clipboard(String(data: Data(try read(n)), encoding: .isoLatin1) ?? "") }
        case let t: throw CommandError("Message VNC inconnu (\(t))")
        }
    }

    // Presse-papiers étendu (extension publique du protocole RFB, « Extended Clipboard Pseudo-Encoding »).
    private enum Clip { static let text = 1, caps = 1 << 24, request = 1 << 25, peek = 1 << 26, notify = 1 << 27, provide = 1 << 28, limit = 16 << 20 }
    private func clip(_ flags: Int, _ data: [UInt8] = []) -> [UInt8] { [6, 0, 0, 0] + be32(-(4 + data.count)) + be32(flags) + data }

    private func extendedClipboard(_ m: [UInt8]) throws {
        guard m.count >= 4 else { return }
        let flags = m[..<4].reduce(0) { $0 << 8 | Int($1) }
        if flags & Clip.caps != 0 {
            guard flags & Clip.text != 0 else { return }
            // Taille 0 : le serveur annonce un changement, et n'envoie le texte que sur demande.
            try send(clip(Clip.caps | Clip.text | Clip.request | Clip.peek | Clip.notify | Clip.provide, be32(0)))
            let waiting = lock.withLock { extended = true; return !clipboard.isEmpty }
            if waiting { try send(clip(Clip.notify | Clip.text)) }
        } else if flags & Clip.notify != 0 {
            if flags & Clip.text != 0 { try send(clip(Clip.request | Clip.text)) }
        } else if flags & Clip.peek != 0 {
            try send(clip(Clip.notify | (lock.withLock { clipboard.isEmpty } ? 0 : Clip.text)))
        } else if flags & Clip.request != 0, flags & Clip.text != 0 {
            try send(clip(Clip.provide | Clip.text, try Self.packClipboard(lock.withLock { clipboard })))
        } else if flags & Clip.provide != 0, flags & Clip.text != 0 {
            events.clipboard(try Self.unpackClipboard(Array(m[4...])))
        }
    }
    /// Texte UTF-8 en fins de ligne CRLF, terminé par NUL, précédé de sa taille, puis compressé.
    static func packClipboard(_ s: String) throws -> [UInt8] {
        let t = Array(s.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\n", with: "\r\n").utf8) + [0]
        let raw = [UInt8(t.count >> 24 & 255), UInt8(t.count >> 16 & 255), UInt8(t.count >> 8 & 255), UInt8(t.count & 255)] + t
        var n = compressBound(uLong(raw.count)), out = [UInt8](repeating: 0, count: Int(n))
        guard compress(&out, &n, raw, uLong(raw.count)) == Z_OK else { throw CommandError("Compression impossible") }
        return Array(out[..<Int(n)])
    }
    static func unpackClipboard(_ d: [UInt8]) throws -> String {
        var z = z_stream()
        guard inflateInit_(&z, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size)) == Z_OK else { throw CommandError("zlib indisponible") }
        defer { inflateEnd(&z) }
        let raw = try inflateAll(&z, d, limit: Clip.limit)
        guard raw.count >= 4 else { return "" }
        let n = raw[..<4].reduce(0) { $0 << 8 | Int($1) }
        guard n <= raw.count - 4 else { throw CommandError("Presse-papiers VNC tronqué") }
        return String(decoding: raw[4..<4 + n].prefix { $0 != 0 }, as: UTF8.self).replacingOccurrences(of: "\r\n", with: "\n")
    }

    private func blit(_ p: [UInt8], _ x: Int, _ y: Int, _ w: Int, _ h: Int) {
        lock.lock(); defer { lock.unlock() }
        pixels.withUnsafeMutableBytes { d in p.withUnsafeBytes { s in for r in 0..<h { memcpy(d.baseAddress! + ((y + r) * width + x) * 4, s.baseAddress! + r * w * 4, w * 4) } } }
    }
    private func copy(from sx: Int, _ sy: Int, _ x: Int, _ y: Int, _ w: Int, _ h: Int) {
        guard sx + w <= width, sy + h <= height else { return }
        lock.lock(); defer { lock.unlock() }
        pixels.withUnsafeMutableBytes { d in
            // De bas en haut si la zone descend, pour ne pas écraser la source.
            for r in 0..<h { let row = sy < y ? h - 1 - r : r; memmove(d.baseAddress! + ((y + row) * width + x) * 4, d.baseAddress! + ((sy + row) * width + sx) * 4, w * 4) }
        }
    }

    private func cursor(_ w: Int, _ h: Int, _ hx: Int, _ hy: Int) throws {
        guard w <= 512, h <= 512 else { throw CommandError("Pointeur démesuré") }
        var p = Array(try read(w * h * 4)); let stride = (w + 7) / 8, mask = Array(try read(stride * h))
        for y in 0..<h { for x in 0..<w { p[(y * w + x) * 4 + 3] = mask[y * stride + x / 8] >> UInt8(7 - x % 8) & 1 == 1 ? 255 : 0 } }
        for i in Swift.stride(from: 0, to: p.count, by: 4) where p[i + 3] == 0 { p[i] = 0; p[i + 1] = 0; p[i + 2] = 0 }
        events.cursor(Data(p), w, h, hx, hy)
    }

    private struct Tile {
        let w: Int, h: Int; var p: [UInt8]
        init(_ w: Int, _ h: Int) { self.w = w; self.h = h; p = [UInt8](repeating: 0, count: w * h * 4) }
        mutating func fill(_ c: ArraySlice<UInt8>, _ x: Int, _ y: Int, _ fw: Int, _ fh: Int) throws {
            guard x + fw <= w, y + fh <= h, c.count >= 3 else { throw CommandError("Tuile VNC invalide") }
            for r in y..<y + fh { for i in x..<x + fw { set(r * w + i, c) } }
        }
        mutating func set(_ i: Int, _ c: ArraySlice<UInt8>) { let s = c.startIndex; p[i * 4] = c[s]; p[i * 4 + 1] = c[s + 1]; p[i * 4 + 2] = c[s + 2] }
    }
    private func tiles(_ x: Int, _ y: Int, _ w: Int, _ h: Int, _ size: Int, _ body: (_ tw: Int, _ th: Int) throws -> Tile) throws {
        for ty in stride(from: 0, to: h, by: size) { for tx in stride(from: 0, to: w, by: size) {
            let t = try body(min(size, w - tx), min(size, h - ty)); blit(t.p, x + tx, y + ty, t.w, t.h)
        } }
    }

    private func hextile(_ x: Int, _ y: Int, _ w: Int, _ h: Int) throws {
        var back: ArraySlice<UInt8> = [0, 0, 0, 0], front: ArraySlice<UInt8> = [0, 0, 0, 0]
        try tiles(x, y, w, h, 16) { tw, th in
            var t = Tile(tw, th); let flags = try u8()
            if flags & 1 != 0 { t.p = Array(try read(tw * th * 4)); return t }
            if flags & 2 != 0 { back = ArraySlice(Array(try read(4))) }
            if flags & 4 != 0 { front = ArraySlice(Array(try read(4))) }
            try t.fill(back, 0, 0, tw, th)
            if flags & 8 != 0 {
                for _ in 0..<(try u8()) {
                    let c = flags & 16 != 0 ? ArraySlice(Array(try read(4))) : front, xy = try u8(), wh = try u8()
                    try t.fill(c, xy >> 4, xy & 15, (wh >> 4) + 1, (wh & 15) + 1)
                }
            }
            return t
        }
    }

    private func inflateImage(_ data: [UInt8], limit: Int) throws -> [UInt8] {
        if !streamOpen { guard inflateInit_(&stream, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size)) == Z_OK else { throw CommandError("zlib indisponible") }; streamOpen = true }
        return try Self.inflateAll(&stream, data, limit: limit)
    }
    private static func inflateAll(_ stream: inout z_stream, _ data: [UInt8], limit: Int) throws -> [UInt8] {
        var source = data, out: [UInt8] = [], chunk = [UInt8](repeating: 0, count: 1 << 18)
        try source.withUnsafeMutableBufferPointer { s in
            stream.next_in = s.baseAddress; stream.avail_in = uInt(s.count)
            repeat {
                let n = try chunk.withUnsafeMutableBufferPointer { c -> Int in
                    stream.next_out = c.baseAddress; stream.avail_out = uInt(c.count)
                    let e = inflate(&stream, Z_SYNC_FLUSH)
                    guard e == Z_OK || e == Z_BUF_ERROR || e == Z_STREAM_END else { throw CommandError("Données VNC corrompues") }
                    return c.count - Int(stream.avail_out)
                }
                out.append(contentsOf: chunk[..<n])
                if out.count > limit { throw CommandError("Données VNC démesurées") }
                if n < chunk.count { break }
            } while true
        }
        return out
    }

    private func zrle(_ x: Int, _ y: Int, _ w: Int, _ h: Int) throws {
        let d = try inflateImage(Array(try read(try length())), limit: w * h * 5 + (w * h / 4096 + w + h) * 512 + 4096)
        var i = 0
        func take(_ n: Int) throws -> ArraySlice<UInt8> { guard i + n <= d.count else { throw CommandError("Image VNC tronquée") }; defer { i += n }; return d[i..<i + n] }
        func run() throws -> Int { var n = 1; while true { let b = Int(try take(1).first!); n += b; if b != 255 { return n } } }
        try tiles(x, y, w, h, 64) { tw, th in
            var t = Tile(tw, th); let kind = Int(try take(1).first!), total = tw * th
            // Une couleur compacte fait 3 octets : l'octet de poids fort, inutilisé, n'est pas transmis.
            switch kind {
            case 0: for p in 0..<total { t.set(p, try take(3)) }
            case 1: try t.fill(try take(3), 0, 0, tw, th)
            case 2...16:
                let palette = try (0..<kind).map { _ in try take(3) }, bits = kind == 2 ? 1 : kind <= 4 ? 2 : 4
                for r in 0..<th {
                    let row = try take((tw * bits + 7) / 8)
                    for c in 0..<tw {
                        let v = Int(row[row.startIndex + c * bits / 8]) >> (8 - bits - c * bits % 8) & (1 << bits - 1)
                        guard v < kind else { throw CommandError("Palette VNC invalide") }
                        t.set(r * tw + c, palette[v])
                    }
                }
            case 128, 130...255:
                let palette = try (0..<(kind - 128)).map { _ in try take(3) }; var p = 0
                while p < total {
                    var n = 1, c: ArraySlice<UInt8>
                    if kind == 128 { c = try take(3); n = try run() } else {
                        let v = Int(try take(1).first!)
                        guard v & 127 < palette.count else { throw CommandError("Palette VNC invalide") }
                        c = palette[v & 127]; if v > 127 { n = try run() }
                    }
                    guard p + n <= total else { throw CommandError("Tuile VNC invalide") }
                    for k in p..<p + n { t.set(k, c) }
                    p += n
                }
            default: throw CommandError("Tuile VNC inconnue (\(kind))")
            }
            return t
        }
    }

    // MARK: saisie

    // Une file d'attente : un réseau lent ne doit pas figer l'interface.
    private let outgoing = DispatchQueue(label: "vnc.envoi")
    private func post(_ bytes: [UInt8]) { outgoing.async { [self] in if lock.withLock({ live }) { try? send(bytes) } } }
    /// `keysym` : code X11 de la touche.
    public func key(_ keysym: UInt32, _ down: Bool) { post([4, down ? 1 : 0, 0, 0] + be32(Int(keysym))) }
    public func pointer(_ buttons: UInt8, _ x: Int, _ y: Int) { post([5, buttons] + be16(x) + be16(y)) }
    private var screen: [UInt8]?, wanted: (Int, Int)?     // identifiant de l'écran, connu après la première réponse
    /// Demande au serveur une autre taille d'écran (message SetDesktopSize, extension publique du protocole RFB).
    public func setSize(_ w: Int, _ h: Int) {
        guard let id = lock.withLock({ if screen == nil { wanted = (w, h) }; return screen }) else { return }
        post([251, 0] + be16(w) + be16(h) + [1, 0] + id + be16(0) + be16(0) + be16(w) + be16(h) + be32(0))
    }
    public func setClipboard(_ s: String) {
        // Une chaîne lue dans le presse-papiers peut être décomposée (« e » + accent) : inconnue de Latin-1.
        let s = s.precomposedStringWithCanonicalMapping
        if lock.withLock({ clipboard = s; return extended }) { post(clip(Clip.notify | (s.isEmpty ? 0 : Clip.text))); return }
        let d = Array(s.data(using: .isoLatin1, allowLossyConversion: true) ?? Data())
        post([6, 0, 0, 0] + be32(d.count) + d)
    }
    /// Code X11 d'un caractère : Latin-1 tel quel, le reste décalé (RFC 6143, 7.5.4).
    public static func keysym(_ c: Unicode.Scalar) -> UInt32 { c.value < 256 ? c.value : 0x0100_0000 | c.value }
}
