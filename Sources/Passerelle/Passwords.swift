import AppKit
import PasserelleCore
import Security

/// Mots de passe des sessions, dans le Trousseau de macOS.
enum Passwords {
    private static func query(_ id: String) -> [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: "Passerelle", kSecAttrAccount: id]
    }
    static func get(_ id: String) -> String? {
        var out: CFTypeRef?
        guard SecItemCopyMatching(query(id).merging([kSecReturnData: true]) { $1 } as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return String(data: d, encoding: .utf8)
    }
    static func set(_ id: String, _ value: String) throws {
        SecItemDelete(query(id) as CFDictionary)
        let status = SecItemAdd(query(id).merging([kSecValueData: Data(value.utf8), kSecAttrLabel: "Passerelle"]) { $1 } as CFDictionary, nil)
        if status != errSecSuccess { throw CommandError("Trousseau : \(SecCopyErrorMessageString(status, nil) as String? ?? "erreur \(status)")") }
    }
    static func delete(_ id: String) { SecItemDelete(query(id) as CFDictionary) }
}

/// ssh relance ce même programme pour poser ses questions quand un mot de passe est enregistré.
enum Askpass {
    static func environment(for s: Session) -> [String: String] {
        ["SSH_ASKPASS": Bundle.main.executablePath ?? "", "SSH_ASKPASS_REQUIRE": "force", "PASSERELLE_ASKPASS": s.id.uuidString,
         "PASSERELLE_USER": s.user, "PASSERELLE_HOST": s.host, "PASSERELLE_ONCE": NSTemporaryDirectory() + "psl-once-" + UUID().uuidString]
    }

    @MainActor static func run(_ id: String) -> Never {
        let env = ProcessInfo.processInfo.environment, prompt = CommandLine.arguments.dropFirst().first ?? ""
        // Une seule tentative automatique : un mot de passe périmé ne doit pas verrouiller le compte.
        if Session.isPasswordPrompt(prompt, user: env["PASSERELLE_USER"] ?? "", host: env["PASSERELLE_HOST"] ?? ""),
           let once = env["PASSERELLE_ONCE"], claim(once),
           let password = Passwords.get(id) { print(password); exit(0) }
        NSApplication.shared.setActivationPolicy(.accessory)
        NSApp.activate(ignoringOtherApps: true)
        if prompt.contains("(yes/no") {
            let ok = confirm("Clé d'hôte inconnue", prompt, action: "Faire confiance")
            print(ok ? "yes" : "no"); exit(0)
        }
        guard let answer = askSecret("Connexion SSH", prompt) else { exit(1) }
        print(answer); exit(0)
    }
}

/// Crée le fichier ; faux s'il existait déjà.
private func claim(_ path: String) -> Bool {
    let fd = open(path, O_CREAT | O_EXCL | O_WRONLY, 0o600)
    if fd >= 0 { close(fd) }
    return fd >= 0
}

@MainActor func confirm(_ title: String, _ detail: String, action: String) -> Bool {
    let a = NSAlert()
    a.messageText = title; a.informativeText = detail
    a.addButton(withTitle: action); a.addButton(withTitle: "Annuler")
    return a.runModal() == .alertFirstButtonReturn
}

@MainActor func askSecret(_ title: String, _ detail: String) -> String? { askCredentials(title, detail, user: nil)?.1 }

/// `user` nil : ne demande que le mot de passe.
@MainActor func askCredentials(_ title: String, _ detail: String, user: String?) -> (String, String)? {
    let a = NSAlert(), name = NSTextField(string: user ?? ""), secret = NSSecureTextField()
    a.messageText = title; a.informativeText = detail
    name.placeholderString = "DOMAINE\\utilisateur"; secret.placeholderString = "Mot de passe"
    name.setAccessibilityLabel("Utilisateur"); secret.setAccessibilityLabel("Mot de passe")
    let box = NSView(frame: NSRect(x: 0, y: 0, width: 280, height: user == nil ? 24 : 56))
    secret.frame = NSRect(x: 0, y: 0, width: 280, height: 24); box.addSubview(secret)
    if user != nil { name.frame = NSRect(x: 0, y: 32, width: 280, height: 24); box.addSubview(name); name.nextKeyView = secret }
    a.accessoryView = box
    a.addButton(withTitle: "Se connecter"); a.addButton(withTitle: "Annuler")
    a.window.initialFirstResponder = user?.isEmpty == true ? name : secret
    return a.runModal() == .alertFirstButtonReturn ? (name.stringValue, secret.stringValue) : nil
}
