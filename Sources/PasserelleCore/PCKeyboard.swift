import Foundation

/// Touches d'un clavier PC français, pour les serveurs RDP qui n'acceptent pas de caractères Unicode.
/// Un clavier de Mac n'a pas la même disposition : envoyer la touche de même position donnerait un autre signe.
public enum PCKeyboard {
    public struct Stroke: Equatable, Sendable { public let code: UInt32, shift: Bool, altGr: Bool }

    // Code de touche, puis signe seul, avec Maj, avec AltGr.
    private static let keys: [(UInt32, String)] = [
        (0x02, "&1"), (0x03, "é2~"), (0x04, "\"3#"), (0x05, "'4{"), (0x06, "(5["), (0x07, "-6|"), (0x08, "è7`"), (0x09, "_8\\"), (0x0A, "ç9^"), (0x0B, "à0@"), (0x0C, ")°]"), (0x0D, "=+}"),
        (0x10, "aA"), (0x11, "zZ"), (0x12, "eE€"), (0x13, "rR"), (0x14, "tT"), (0x15, "yY"), (0x16, "uU"), (0x17, "iI"), (0x18, "oO"), (0x19, "pP"), (0x1B, "$£¤"),
        (0x1E, "qQ"), (0x1F, "sS"), (0x20, "dD"), (0x21, "fF"), (0x22, "gG"), (0x23, "hH"), (0x24, "jJ"), (0x25, "kK"), (0x26, "lL"), (0x27, "mM"), (0x28, "ù%"), (0x2B, "*µ"),
        (0x56, "<>"), (0x2C, "wW"), (0x2D, "xX"), (0x2E, "cC"), (0x2F, "vV"), (0x30, "bB"), (0x31, "nN"), (0x32, ",?"), (0x33, ";."), (0x34, ":/"), (0x35, "!§"), (0x29, "²"), (0x39, " "),
    ]
    private static let table = Dictionary(uniqueKeysWithValues: keys.flatMap { k, signs in signs.enumerated().map { ($1, Stroke(code: k, shift: $0 == 1, altGr: $0 == 2)) } })

    /// Frappes qui produisent ce caractère ; vide s'il n'existe pas sur ce clavier.
    public static func french(_ c: Character) -> [Stroke] {
        if let s = table[c] { return [s] }
        // Touche morte ^ ou ¨, puis la voyelle.
        let parts = Array(String(c).decomposedStringWithCanonicalMapping.unicodeScalars)
        guard parts.count == 2, let letter = table[Character(parts[0])], parts[1].value == 0x302 || parts[1].value == 0x308 else { return [] }
        return [Stroke(code: 0x1A, shift: parts[1].value == 0x308, altGr: false), letter]
    }
}
