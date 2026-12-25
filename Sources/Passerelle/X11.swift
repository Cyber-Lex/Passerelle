import AppKit
import PasserelleCore
import SwiftUI

/// Affichage des programmes graphiques distants par XQuartz.
@MainActor enum X11 {
    enum State { case missing, restart, ready
        var advice: String {
            switch self { case .missing: "XQuartz n'est pas installé."; case .restart: "XQuartz est installé, mais il faut fermer puis rouvrir votre session macOS."; case .ready: "XQuartz est prêt." }
        }
    }
    /// XQuartz reste possible, pour l'accélération 3D ou des fenêtres séparées.
    static var useXQuartz: Bool { UserDefaults.standard.bool(forKey: "xquartz") }
    static var tools: URL { Bundle.main.resourceURL!.appending(path: "x11") }
    static var app: URL? { NSWorkspace.shared.urlForApplication(withBundleIdentifier: "org.xquartz.X11") }
    /// Une application déjà lancée n'a pas la variable : on la demande aussi à launchd.
    static var display: String? {
        if let d = ProcessInfo.processInfo.environment["DISPLAY"], !d.isEmpty { return d }
        let p = Process(), out = Pipe(); p.executableURL = URL(fileURLWithPath: "/bin/launchctl"); p.arguments = ["getenv", "DISPLAY"]; p.standardOutput = out; p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return nil }
        let d = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        return d.isEmpty ? nil : d
    }
    static var state: State { app == nil ? .missing : display == nil ? .restart : .ready }
    static func launch() { if let app { NSWorkspace.shared.openApplication(at: app, configuration: .init()) } }
}

struct X11Guide: View {
    let model: AppModel
    @AppStorage("xquartz") private var xquartz = false
    @Environment(\.dismiss) private var dismiss
    @State private var state = X11.state
    @State private var result = ""
    @State private var testing = false
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Affichage graphique distant (X11)").font(.title2)
            Text("Un programme graphique lancé sur un serveur SSH peut s'afficher sur ce Mac. Passerelle contient tout ce qu'il faut : rien à installer.").foregroundStyle(.secondary)
            Picker("Affichage", selection: $xquartz) { Text("Intégré, dans un onglet").tag(false); Text("XQuartz, en fenêtres séparées (3D)").tag(true) }.pickerStyle(.radioGroup)
            if xquartz {
            step(1, "Installer XQuartz", done: state != .missing) {
                HStack {
                    Button("Ouvrir xquartz.org") { NSWorkspace.shared.open(URL(string: "https://www.xquartz.org")!) }
                    Button("Copier la commande Homebrew") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString("brew install --cask xquartz", forType: .string) }.help("brew install --cask xquartz")
                }
            }
            step(2, "Fermer puis rouvrir la session macOS", done: state == .ready) { Text("Menu Pomme > Fermer la session. macOS ne déclare l'écran X11 qu'à l'ouverture de session.").foregroundStyle(.secondary) }
            }
            step(xquartz ? 3 : 1, "Activer X11 dans la session SSH", done: nil) { Text("Session > Modifier, option « Affichage X11 ». Essayez ensuite « xclock » ou « xeyes » sur le serveur.").foregroundStyle(.secondary) }
            if !result.isEmpty { Text(result).textSelection(.enabled) }
            HStack {
                if xquartz {
                    Button("Vérifier à nouveau") { state = X11.state; result = state.advice }
                    Button("Tester XQuartz") { Task { await test() } }.disabled(state != .ready || testing)
                } else { Button("Ouvrir l'écran X11") { dismiss(); model.showX11Screen() } }
                if testing { ProgressView().controlSize(.small) }
                Spacer()
                Button("Fermer") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }.padding(20).frame(width: 540).onChange(of: xquartz) { result = "" }
    }
    private func step(_ n: Int, _ title: String, done: Bool?, @ViewBuilder _ content: () -> some View) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: done == true ? "checkmark.circle.fill" : "\(n).circle").font(.title2).foregroundStyle(done == true ? .green : .secondary).accessibilityLabel(done == true ? "Fait" : "Étape \(n)")
            VStack(alignment: .leading, spacing: 5) { Text(title).font(.headline); if done != true { content() } }
        }
    }
    /// Une vraie connexion à l'écran : elle démarre XQuartz si besoin.
    private func test() async {
        testing = true; defer { testing = false }
        guard let d = X11.display else { state = X11.state; return }
        do {
            let out = try await runProcess("/opt/X11/bin/xdpyinfo", ["-display", d])
            let size = out.firstMatch(of: #/dimensions:\s+(\S+) pixels/#).map { String($0.1) } ?? "?"
            result = "L'écran X11 répond (\(size) pixels)."
        } catch { result = "L'écran X11 ne répond pas : \(error.localizedDescription)" }
    }
}
