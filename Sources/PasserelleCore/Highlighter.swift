/// Repère les mots à colorer dans une ligne de terminal. Les couleurs sont des numéros ANSI (0 à 15).
/// Découpage à la main : une expression régulière rendait l'affichage d'un gros journal dix fois plus lent.
public enum Highlighter {
    private static let words: [(color: UInt8, list: String)] = [
        (9, "error errors erreur erreurs fail failed fails failure failures échec échoué fatal critical critique panic denied refuse refused refusé invalid unreachable segfault timeout"),
        (11, "warn warning warnings avertissement attention deprecated obsolète skipped pending retry retrying"),
        (10, "ok success successful successfully succès succeeded passed réussi done terminé active running enabled connected established listening"),
        (14, "info notice debug trace"),
    ]
    private static let table: [ArraySlice<UInt16>: UInt8] = Dictionary(uniqueKeysWithValues: words.flatMap { c, l in l.split(separator: " ").map { (ArraySlice(Array($0.utf16)), c) } })
    private static let longest = table.keys.map(\.count).max()!
    private static let phrases = ["not found", "no such file", "timed out", "time out"].map { Array($0.utf16) }
    private static let schemes = ["http", "https", "ftp", "ftps", "ssh"].map { ArraySlice(Array($0.utf16)) }
    private static let slashes = Array("://".utf16)

    private static func isDigit(_ c: UInt16) -> Bool { c >= 48 && c <= 57 }
    private static func isWord(_ c: UInt16) -> Bool { c >= 97 && c <= 122 || isDigit(c) || c == 95 || c >= 0xC0 && c != 0xD7 && c != 0xF7 && !(0x2000...0x2FFF).contains(c) }
    /// Fin des chiffres à partir de `i`, au plus `limit` ; nil s'il n'y en a pas ou s'il y en a trop.
    private static func digits(_ s: [UInt16], _ i: Int, _ limit: Int) -> Int? {
        var j = i
        while j < s.count, isDigit(s[j]) { j += 1 }
        return j > i && j - i <= limit && (j == s.count || !isWord(s[j])) ? j : nil
    }
    private static func address(_ s: [UInt16], _ start: Int) -> Int? {
        guard var end = digits(s, start, 3) else { return nil }
        for _ in 0..<3 {
            guard end < s.count, s[end] == 46, let e = digits(s, end + 1, 3) else { return nil }
            end = e
        }
        if end < s.count, s[end] == 58 || s[end] == 47, let e = digits(s, end + 1, 5) { end = e }
        return end
    }

    /// Une unité UTF-16 par cellule : les plages rendues sont directement des colonnes.
    public static func matches(_ cells: [UInt16]) -> [(range: Range<Int>, color: UInt8)] {
        // Minuscules ASCII et latin-1 : la longueur ne change pas.
        let s = cells.map { ($0 >= 65 && $0 <= 90) || ($0 >= 0xC0 && $0 <= 0xDE && $0 != 0xD7) ? $0 + 32 : $0 }
        var found: [(range: Range<Int>, color: UInt8)] = [], i = 0
        while i < s.count {
            guard isWord(s[i]) else { i += 1; continue }
            let start = i
            while i < s.count, isWord(s[i]) { i += 1 }
            let word = s[start..<i]
            if i < s.count, s[i] == 58, s[i...].starts(with: slashes), schemes.contains(word) {
                var end = i + 3
                while end < s.count, s[end] > 32, ![34, 39, 60, 62].contains(s[end]) { end += 1 }
                if end > i + 3 { found.append((start..<end, 12)); i = end }
            } else if isDigit(s[start]) {
                if let end = address(s, start) { found.append((start..<end, 13)); i = end }
            } else if word.count <= longest, let c = table[word] {
                found.append((start..<i, c))
            } else if s[start] == 110 || s[start] == 116,
                      let p = phrases.first(where: { s[start...].starts(with: $0) && (start + $0.count == s.count || !isWord(s[start + $0.count])) }) {
                found.append((start..<start + p.count, 9)); i = start + p.count
            }
        }
        return found
    }
}
