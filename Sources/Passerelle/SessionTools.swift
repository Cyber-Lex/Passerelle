import PasserelleCore
import SwiftUI

/// Change un réglage commun à plusieurs sessions. Seules les lignes cochées sont appliquées.
struct GroupEditor: View {
    let model: AppModel, sessions: [Session]
    @Environment(\.dismiss) private var dismiss
    @State private var draft = Session()
    @State private var on = Set<String>()

    private var users: Int { sessions.count { ![.shell, .serial, .web].contains($0.kind) } }
    private var keys: Int { sessions.count { Self.hasKey($0) } }
    private static func hasKey(_ s: Session) -> Bool { s.kind.usesSSH || s.kind == .mosh || s.usesSSHGateway }
    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section("\(sessions.count) sessions : " + sessions.prefix(6).map(\.title).joined(separator: ", ") + (sessions.count > 6 ? "…" : "")) {
                    row("Utilisateur", "user", users) { TextField("Utilisateur", text: $draft.user, prompt: Text("Vide : aucun")).labelsHidden() }
                    row("Clé privée", "key", keys) { FileField(label: "Clé privée", path: $draft.keyPath, prompt: "Vide : celles de l'agent").labelsHidden() }
                    row("Dossier", "folder", sessions.count) { TextField("Dossier", text: $draft.folder, prompt: Text("Production/Web")).labelsHidden() }
                    row("Icône", "icon", sessions.count) { IconPicker(session: $draft).labelsHidden() }
                    row("Couleur", "color", sessions.count) { Picker("Couleur", selection: $draft.color) { Text("Aucune").tag(""); ForEach(tabColors, id: \.0) { Text($0.0).tag($0.0) } }.labelsHidden() }
                }
                Text("Les mots de passe enregistrés ne changent pas. Une copie des sessions est faite avant.").font(.caption).foregroundStyle(.secondary)
            }.formStyle(.grouped)
            HStack {
                Spacer()
                Button("Annuler", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Appliquer") { apply() }.keyboardShortcut(.defaultAction).disabled(on.isEmpty)
            }.padding()
        }.frame(width: 560, height: 420)
    }
    private func row(_ label: String, _ id: String, _ count: Int, @ViewBuilder _ field: () -> some View) -> some View {
        HStack {
            Toggle(label + (count < sessions.count ? " (\(count) sur \(sessions.count))" : ""), isOn: Binding(get: { on.contains(id) }, set: { if $0 { on.insert(id) } else { on.remove(id) } }))
                .toggleStyle(.checkbox).frame(width: 170, alignment: .leading).disabled(count == 0)
            field().disabled(!on.contains(id)).frame(maxWidth: .infinity, alignment: .trailing)
        }
    }
    private func apply() {
        model.update(Set(sessions.map(\.id))) { s in
            if on.contains("user"), ![.shell, .serial, .web].contains(s.kind) { s.user = draft.user }
            if on.contains("key"), Self.hasKey(s) { s.keyPath = draft.keyPath }
            if on.contains("folder") { s.folder = AppModel.tidy(draft.folder) }
            if on.contains("icon") { s.icon = draft.icon }
            if on.contains("color") { s.color = draft.color }
        }
        dismiss()   // un refus s'affiche ensuite sur la fenêtre principale
    }
}

struct MobaImport: Identifiable { let id = UUID(); let sessions: [Session], icons: [UUID: Int] }

/// Les dessins de MobaXterm lui appartiennent : l'utilisateur choisit l'équivalent d'ici, retenu pour les imports suivants.
struct MobaIconsView: View {
    let model: AppModel, found: MobaImport
    @Environment(\.dismiss) private var dismiss
    @State private var choice: [Int: String] = [:]
    private static let key = "mobaIcons"
    private var numbers: [Int] { Set(found.icons.values).sorted() }

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section("Icônes choisies dans MobaXterm") {
                    Text("Ces sessions ont une icône personnalisée. Le fichier ne donne que son numéro, pas le dessin : choisissez la plus proche.").foregroundStyle(.secondary)
                    ForEach(numbers, id: \.self) { n in
                        let used = found.sessions.filter { found.icons[$0.id] == n }
                        VStack(alignment: .leading, spacing: 4) {
                            IconPicker(session: Binding(get: { var s = used.first ?? Session(); s.icon = choice[n] ?? ""; return s }, set: { choice[n] = $0.icon }), label: "Icône n° \(n)")
                            Text(used.prefix(5).map(\.title).joined(separator: ", ") + (used.count > 5 ? "… (\(used.count))" : "")).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }.formStyle(.grouped)
            HStack {
                Text("\(found.sessions.count) session(s) à importer").foregroundStyle(.secondary)
                Spacer()
                Button("Annuler", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Importer") {
                    UserDefaults.standard.set(Dictionary(uniqueKeysWithValues: choice.map { ("\($0)", $1) }), forKey: Self.key)
                    model.add(found.sessions.map { var s = $0; if let n = found.icons[s.id], let c = choice[n] { s.icon = c }; return s }); dismiss()
                }.keyboardShortcut(.defaultAction)
            }.padding()
        }.frame(width: 500, height: 440)
        .onAppear { for (k, v) in UserDefaults.standard.dictionary(forKey: Self.key) as? [String: String] ?? [:] { if let n = Int(k) { choice[n] = v } } }
    }
}
