import Foundation

/// Protocole Telnet côté client : RFC 854 (commandes), 855 (options), 857 (écho), 858 (SGA), 1073 (taille), 1091 (type).
public struct TelnetCodec {
    private enum State { case data, cr, iac, option(UInt8), sub, subIAC }
    private static let iac: UInt8 = 255, dont: UInt8 = 254, `do`: UInt8 = 253, wont: UInt8 = 252, will: UInt8 = 251, sb: UInt8 = 250, se: UInt8 = 240
    private static let binary: UInt8 = 0, echo: UInt8 = 1, sga: UInt8 = 3, type: UInt8 = 24, naws: UInt8 = 31
    private var state = State.data, sub: [UInt8] = []
    private var local = Set<UInt8>(), remote = Set<UInt8>()   // options actives de chaque côté
    private var size: (cols: Int, rows: Int)
    private let terminal: String

    public init(cols: Int, rows: Int, terminal: String = "xterm-256color") { size = (cols, rows); self.terminal = terminal }
    /// Le serveur affiche lui-même ce qui est tapé.
    public var remoteEcho: Bool { remote.contains(Self.echo) }

    /// Sépare le texte à afficher des réponses à renvoyer.
    public mutating func receive(_ bytes: some Sequence<UInt8>) -> (text: [UInt8], reply: [UInt8]) {
        var text: [UInt8] = [], reply: [UInt8] = []
        for b in bytes {
            switch state {
            case .data, .cr:
                if b == Self.iac { state = .iac; continue }
                // « CR NUL » représente un retour chariot seul.
                if case .cr = state, b == 0, !remote.contains(Self.binary) { state = .data; continue }
                state = b == 13 ? .cr : .data; text.append(b)
            case .iac:
                switch b {
                case Self.iac: text.append(b); state = .data
                case Self.will, Self.wont, Self.do, Self.dont: state = .option(b)
                case Self.sb: sub = []; state = .sub
                default: state = .data
                }
            case .option(let verb): reply += negotiate(verb, b); state = .data
            case .sub: if b == Self.iac { state = .subIAC } else if sub.count < 1024 { sub.append(b) }
            case .subIAC:
                if b == Self.iac { sub.append(b); state = .sub; continue }
                // « SEND » du type de terminal.
                if b == Self.se, sub == [Self.type, 1] { reply += [Self.iac, Self.sb, Self.type, 0] + Array(terminal.utf8) + [Self.iac, Self.se] }
                state = .data
            }
        }
        return (text, reply)
    }

    /// Ne répond qu'à un changement d'état, sinon deux machines pourraient se répondre sans fin.
    private mutating func negotiate(_ verb: UInt8, _ o: UInt8) -> [UInt8] {
        switch verb {
        case Self.will:
            guard [Self.binary, Self.echo, Self.sga].contains(o) else { return [Self.iac, Self.dont, o] }
            return remote.insert(o).inserted ? [Self.iac, Self.do, o] : []
        case Self.wont: return remote.remove(o) != nil ? [Self.iac, Self.dont, o] : []
        case Self.do:
            guard [Self.binary, Self.sga, Self.type, Self.naws].contains(o) else { return [Self.iac, Self.wont, o] }
            guard local.insert(o).inserted else { return [] }
            return [Self.iac, Self.will, o] + (o == Self.naws ? resize(cols: size.cols, rows: size.rows) : [])
        default: return local.remove(o) != nil ? [Self.iac, Self.wont, o] : []
        }
    }

    public mutating func resize(cols: Int, rows: Int) -> [UInt8] {
        size = (cols, rows)
        guard local.contains(Self.naws) else { return [] }
        let v = [UInt8(cols >> 8 & 255), UInt8(cols & 255), UInt8(rows >> 8 & 255), UInt8(rows & 255)]
        return [Self.iac, Self.sb, Self.naws] + v.flatMap { $0 == Self.iac ? [$0, $0] : [$0] } + [Self.iac, Self.se]
    }

    public func send(_ bytes: some Sequence<UInt8>) -> [UInt8] {
        bytes.flatMap { b -> [UInt8] in b == Self.iac ? [b, b] : b == 13 && !local.contains(Self.binary) ? [13, 0] : [b] }
    }
}

public enum Parity: String, Codable, CaseIterable { case none = "Aucune", even = "Paire", odd = "Impaire" }
public enum FlowControl: String, Codable, CaseIterable { case none = "Aucun", software = "XON/XOFF", hardware = "RTS/CTS" }

/// Relie le pseudo-terminal de l'onglet à une connexion Telnet ou à un port série.
/// L'application se relance elle-même dans ce rôle : journal, saisie simultanée et reconnexion marchent comme pour ssh.
public enum Console {
    private static func fail(_ message: String) -> Never { FileHandle.standardError.write(Data((message + "\r\n").utf8)); exit(1) }
    private static func errno_() -> String { String(cString: strerror(errno)) }

    /// `spec` : arguments produits par `Session.consoleArguments`.
    public static func run(_ spec: [String]) -> Never {
        if spec.count == 3, spec[0] == "telnet" {
            print("Connexion à \(spec[1]):\(spec[2])… Telnet n'est pas chiffré.\r"); fflush(stdout)
            pump(connect(spec[1], spec[2]), telnet: true)
        }
        if spec.count == 7, spec[0] == "serial", let baud = UInt(spec[2]) {
            pump(openSerial(spec[1], baud, dataBits: spec[3], parity: Parity(rawValue: spec[4]) ?? .none, twoStops: spec[5] == "2", flow: FlowControl(rawValue: spec[6]) ?? .none), telnet: false)
        }
        if spec.count == 4, FileServer.Kind(rawValue: spec[0]) != nil { do { try FileServer.console(spec) } catch { fail(error.localizedDescription) } }
        fail("Arguments invalides")
    }

    public static func connect(_ host: String, _ port: String) -> Int32 {
        var hints = addrinfo(), list: UnsafeMutablePointer<addrinfo>?
        hints.ai_socktype = SOCK_STREAM
        let e = getaddrinfo(host, port, &hints, &list)
        if e != 0 { fail("\(host) : \(String(cString: gai_strerror(e)))") }
        var a = list, last = ""
        while let i = a?.pointee {
            let fd = socket(i.ai_family, i.ai_socktype, i.ai_protocol)
            if fd >= 0 {
                if Darwin.connect(fd, i.ai_addr, i.ai_addrlen) == 0 { var on: Int32 = 1; setsockopt(fd, SOL_SOCKET, SO_KEEPALIVE, &on, 4); return fd }
                last = errno_(); close(fd)
            }
            a = i.ai_next
        }
        fail("Connexion impossible : \(last)")
    }

    private static func openSerial(_ path: String, _ baud: UInt, dataBits: String, parity: Parity, twoStops: Bool, flow: FlowControl) -> Int32 {
        let fd = open(path, O_RDWR | O_NOCTTY | O_NONBLOCK)
        if fd < 0 { fail("\(path) : \(errno_())") }
        var t = termios()
        if tcgetattr(fd, &t) != 0 { fail("\(path) : \(errno_())") }
        cfmakeraw(&t)
        t.c_cflag &= ~tcflag_t(CSIZE | PARENB | PARODD | CSTOPB | CRTSCTS)
        t.c_cflag |= tcflag_t((dataBits == "7" ? CS7 : CS8) | CLOCAL | CREAD)
        if parity != .none { t.c_cflag |= tcflag_t(PARENB) }
        if parity == .odd { t.c_cflag |= tcflag_t(PARODD) }
        if twoStops { t.c_cflag |= tcflag_t(CSTOPB) }
        if flow == .hardware { t.c_cflag |= tcflag_t(CRTSCTS) }
        if flow == .software { t.c_iflag |= tcflag_t(IXON | IXOFF) }
        cfsetspeed(&t, speed_t(baud))
        if tcsetattr(fd, TCSANOW, &t) != 0 { fail("\(path) refuse ces réglages : \(errno_())") }
        _ = fcntl(fd, F_SETFL, 0)
        return fd
    }

    private nonisolated(unsafe) static var resized: sig_atomic_t = 1
    private static func pump(_ fd: Int32, telnet: Bool) -> Never {
        var t = termios()
        let tty = tcgetattr(0, &t) == 0
        if tty { cfmakeraw(&t); tcsetattr(0, TCSANOW, &t) }
        signal(SIGPIPE, SIG_IGN); signal(SIGWINCH) { _ in Console.resized = 1 }
        func write(_ fd: Int32, _ bytes: [UInt8]) {
            var i = 0
            while i < bytes.count {
                let n = bytes[i...].withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
                if n < 0 { if errno == EINTR { continue }; fail("\r\nConnexion interrompue : \(errno_())") }
                i += n
            }
        }
        var codec = TelnetCodec(cols: 80, rows: 24), buffer = [UInt8](repeating: 0, count: 32768)
        while true {
            if resized != 0 {
                resized = 0
                var w = winsize()
                if telnet, ioctl(0, TIOCGWINSZ, &w) == 0, w.ws_col > 0 { write(fd, codec.resize(cols: Int(w.ws_col), rows: Int(w.ws_row))) }
            }
            var p = [pollfd(fd: 0, events: Int16(POLLIN), revents: 0), pollfd(fd: fd, events: Int16(POLLIN), revents: 0)]
            // Délai court : un SIGWINCH arrivé juste avant poll() ne doit pas attendre la prochaine frappe.
            if poll(&p, 2, 500) < 0 { if errno == EINTR { continue }; fail(errno_()) }
            if p[1].revents != 0 {
                let n = read(fd, &buffer, buffer.count)
                if n <= 0 { if n < 0, errno == EINTR { continue }; print("\r\nConnexion fermée par l'autre côté.\r"); exit(0) }
                if telnet { let r = codec.receive(buffer[..<n]); write(1, r.text); write(fd, r.reply) } else { write(1, Array(buffer[..<n])) }
            }
            if p[0].revents != 0 {
                let n = read(0, &buffer, buffer.count)
                if n <= 0 { if n < 0, errno == EINTR { continue }; exit(0) }
                let typed = Array(buffer[..<n])
                if telnet {
                    if !codec.remoteEcho { write(1, typed.flatMap { $0 == 13 ? [13, 10] : [$0] }) }
                    write(fd, codec.send(typed))
                } else { write(fd, typed) }
            }
        }
    }
}
