import Foundation

public enum Importers {
    /// Hôtes nommés de ~/.ssh/config. ssh relit lui-même le fichier : l'alias suffit.
    public static func sshConfig(_ text: String) -> [Session] {
        text.split(whereSeparator: \.isNewline).flatMap { line -> [Session] in
            let words = line.split(whereSeparator: { $0 == " " || $0 == "\t" || $0 == "=" }).map(String.init)
            guard words.first?.lowercased() == "host" else { return [] }
            return words.dropFirst().prefix { !$0.hasPrefix("#") }
                .filter { $0.rangeOfCharacter(from: CharacterSet(charactersIn: "*?!\"")) == nil }
                .map { var s = Session(); s.name = $0; s.host = $0; s.folder = "~/.ssh/config"; return s }
        }
    }

    /// Fichiers .mxtsessions et MobaXterm.ini : sections [Bookmarks…], entrées « nom=#icône#type%hôte%port%utilisateur%… ».
    /// SSH, RDP, VNC, SFTP et Web sont repris ; les mots de passe ne sont jamais lus.
    public static func mobaXterm(_ text: String) -> [Session] { var i: [UUID: Int] = [:]; return mobaXterm(text, icons: &i) }

    /// Icône par défaut de chaque type, d'après la description publique du format (gist de Ruzgfpegk). nil : pas de type équivalent ici.
    private static let mobaIcons: [Int: SessionKind] = [109: .ssh, 98: .telnet, 91: .rdp, 128: .vnc, 130: .ftp, 140: .sftp, 131: .serial, 97: .shell, 313: .web, 145: .mosh, 343: .s3]
    /// `icons` : numéros sans équivalent connu, par session. Les dessins de MobaXterm ne sont pas repris : l'utilisateur choisit.
    public static func mobaXterm(_ text: String, icons: inout [UUID: Int]) -> [Session] {
        var out: [Session] = [], active = false, folder = ""
        for line in text.split(whereSeparator: \.isNewline).map(String.init) {
            if line.hasPrefix("[") { active = line.hasPrefix("[Bookmarks"); folder = ""; continue }
            guard active, let eq = line.firstIndex(of: "=") else { continue }
            let key = String(line[..<eq]), value = String(line[line.index(after: eq)...])
            if key == "SubRep" { folder = value.replacingOccurrences(of: "\\", with: "/"); continue }
            let parts = value.components(separatedBy: "#")
            guard parts.count >= 3 else { continue }
            let f = parts[2].components(separatedBy: "%")
            guard f.count >= 3, let kind = ["0": SessionKind.ssh, "4": .rdp, "5": .vnc, "7": .sftp, "11": .web][f[0]] else { continue }
            var s = Session()
            s.name = key; s.folder = folder; s.kind = kind; s.host = f[1]; if kind != .web { s.port = Int(f[2]) }
            // « <…> » désigne une demande à la connexion ou un identifiant du coffre.
            if kind != .vnc, kind != .web, f.count > 3, !f[3].hasPrefix("<"), !f[3].hasPrefix("[") { s.user = f[3] }
            guard (try? s.validate()) != nil else { continue }
            if let n = Int(parts[1]) {
                if let k = mobaIcons[n] { if k != kind { s.icon = "type:" + k.rawValue } } else { icons[s.id] = n }
            }
            out.append(s)
        }
        return out
    }
}
