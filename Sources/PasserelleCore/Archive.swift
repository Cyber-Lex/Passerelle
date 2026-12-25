import Foundation

/// Fichier d'export des sessions. Les mots de passe restent dans le Trousseau : ils n'y figurent jamais.
public struct SessionArchive: Codable {
    var format = "passerelle-sessions", version = 1
    public var sessions: [Session]

    public init(_ s: [Session]) { sessions = s.map { var c = $0; c.savedPassword = false; return c } }
    public func data() throws -> Data { let e = JSONEncoder(); e.outputFormatting = [.prettyPrinted, .sortedKeys]; return try e.encode(self) }

    /// Accepte aussi une copie automatique (simple liste). Les sessions invalides sont écartées.
    /// `known` : une session déjà présente sous le même identifiant en reçoit un nouveau.
    public static func read(_ data: Data, known: [Session]) throws -> [Session] {
        let found: [Session]
        if let list = try? JSONDecoder().decode([Session].self, from: data) { found = list } else {
            guard let a = try? JSONDecoder().decode(SessionArchive.self, from: data), a.format == "passerelle-sessions" else { throw CommandError("Ce fichier n'est pas un export de sessions Passerelle.") }
            if a.version > 1 { throw CommandError("Ce fichier vient d'une version plus récente de Passerelle.") }
            found = a.sessions
        }
        var ids = Set(known.map(\.id))
        return found.filter { (try? $0.validate()) != nil }.map { s in
            var c = s; c.savedPassword = false
            if !ids.insert(c.id).inserted { c.id = UUID(); ids.insert(c.id) }
            return c
        }
    }
}

/// Recherche de la palette : les lettres tapées doivent se suivre dans le texte, pas forcément côte à côte.
public enum Fuzzy {
    /// Plus haut = meilleur ; nil = ne correspond pas. Accents et majuscules sont ignorés.
    public static func score(_ query: String, _ text: String) -> Int? {
        func fold(_ s: String) -> [Character] { Array(s.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil)) }
        let q = fold(query).filter { !$0.isWhitespace }, t = fold(text)
        if q.isEmpty { return 0 }
        var best: Int?
        // Chaque départ possible : « ser » doit préférer « Mon serveur » à « Systèmes en réseau ».
        for start in t.indices where t[start] == q[0] {
            var score = 0, i = 0, last = start - 1
            for j in start..<t.count where i < q.count && t[j] == q[i] {
                score += j == last + 1 ? 8 : 1
                if j == 0 || !(t[j - 1].isLetter || t[j - 1].isNumber) { score += 6 }
                last = j; i += 1
            }
            if i == q.count { score = score * 4 - (last - start) - min(start, 20); best = max(best ?? .min, score) }
        }
        return best
    }
}
