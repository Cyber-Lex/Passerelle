import PasserelleCore
import SwiftUI

/// Fenêtre « Réglages de session » : types en haut, réglages de base, puis onglets détaillés.
struct SessionEditor: View {
    @State var session: Session
    let isNew: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var problem = ""
    @State private var password = ""
    @State private var page = "main"
    @State private var expert = false
    private let devices = ((try? FileManager.default.contentsOfDirectory(atPath: "/dev")) ?? []).filter { $0.hasPrefix("cu.") }.sorted().map { "/dev/" + $0 }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                ForEach(SessionKind.allCases) { k in
                    Button { session.kind = k; page = "main" } label: {
                        VStack(spacing: 4) {
                            Icon(k.art, 32)
                            Text(k.label).font(.system(size: 12))
                        }.frame(width: 60, height: 62).contentShape(Rectangle())
                            .background(session.kind == k ? Color.accentColor.opacity(0.25) : .clear, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }.buttonStyle(RibbonStyle()).accessibilityAddTraits(session.kind == k ? .isSelected : [])
                }
                Spacer(minLength: 0)
            }.padding(8).background(.bar)
            Divider()
            GroupBox("Réglages \(session.kind.label) de base") { basic.padding(8).frame(maxWidth: .infinity, alignment: .leading) }.padding([.horizontal, .top], 12)
            TabView(selection: $page) {
                Form { main }.formStyle(.grouped).tabItem { Text("Réglages \(session.kind.label) avancés") }.tag("main")
                if hasNetwork { Form { network }.formStyle(.grouped).tabItem { Text("Réseau") }.tag("network") }
                Form { bookmark }.formStyle(.grouped).tabItem { Text("Signet") }.tag("bookmark")
            }.padding(12)
            HStack {
                Text(problem).foregroundStyle(.red).font(.callout).lineLimit(2)
                Spacer()
                Button("Annuler", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Enregistrer") { save(open: false) }
                Button("OK") { save(open: isNew) }.keyboardShortcut(.defaultAction).help(isNew ? "Enregistrer et ouvrir" : "Enregistrer")
            }.padding([.horizontal, .bottom], 14)
        }
        .frame(width: 760, height: 600)
        .sheet(isPresented: $expert) { ExpertSSH(session: $session) }
    }

    private var hasNetwork: Bool { [.ssh, .sftp, .telnet, .rdp, .vnc].contains(session.kind) }
    private var hasPassword: Bool { [.ssh, .sftp, .rdp, .vnc, .ftp, .s3].contains(session.kind) }

    private func save(open: Bool) {
        do {
            try session.validate()
            if !hasPassword { password = ""; session.savedPassword = false }
            if !password.isEmpty {
                if session.kind.usesSSH, session.user.isEmpty { problem = "Indiquez l'utilisateur pour enregistrer son mot de passe."; return }
                try Passwords.set(session.id.uuidString, password); session.savedPassword = true
            }
            if !session.savedPassword { Passwords.delete(session.id.uuidString) }
            if AppModel.shared.save(session) { dismiss(); if open { AppModel.shared.open(session) } } else { problem = "Enregistrement impossible"; }
        } catch { problem = error.localizedDescription }
    }

    // MARK: réglages de base

    @ViewBuilder private var basic: some View {
        switch session.kind {
        case .shell: LabeledContent("Commande au démarrage") { TextField("Shell de connexion", text: $session.command) }
        case .serial:
            HStack {
                Picker("Port série *", selection: $session.device) {
                    Text("Choisir…").tag("")
                    ForEach(devices, id: \.self) { Text($0).tag($0) }
                    if !session.device.isEmpty, !devices.contains(session.device) { Text("\(session.device) (absent)").tag(session.device) }
                }
                Picker("Vitesse *", selection: $session.baud) { ForEach([1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400], id: \.self) { Text(verbatim: "\($0)").tag($0) } }.frame(width: 180)
            }
        case .web: LabeledContent("Adresse *") { TextField("Adresse", text: $session.host, prompt: Text("https://exemple.fr")).textFieldStyle(.roundedBorder) }
        default:
            Grid(alignment: .leading, verticalSpacing: 8) {
                GridRow {
                    Text(session.kind == .s3 ? "Point d'accès" : "Hôte distant *"); TextField("Hôte", text: $session.host, prompt: Text(session.kind == .s3 ? "Amazon S3" : "serveur.exemple.fr")).frame(minWidth: 180)
                    Text(session.kind == .s3 ? "Clé d'accès *" : "Utilisateur"); TextField("Utilisateur", text: $session.user, prompt: Text(session.kind == .rdp ? "DOMAINE\\nom" : session.kind == .ftp ? "anonyme" : session.kind == .vnc ? "pour un Mac" : "")).frame(minWidth: 120)
                    Text("Port"); TextField("Port", value: $session.port, format: .number.grouping(.never), prompt: Text(verbatim: session.kind.defaultPort.map(String.init) ?? "auto")).frame(width: 60)
                }
                if hasPassword {
                    GridRow {
                        Text(session.kind == .s3 ? "Clé secrète" : "Mot de passe")
                        SecureField("Mot de passe", text: $password, prompt: Text(session.savedPassword ? "Enregistré dans le Trousseau" : "Facultatif, gardé dans le Trousseau"))
                        if session.savedPassword { Button("Oublier") { session.savedPassword = false; password = "" } }
                    }
                }
            }.textFieldStyle(.roundedBorder)
        }
    }

    // MARK: réglages avancés

    @ViewBuilder private var main: some View {
        switch session.kind {
        case .ssh:
            Section {
                Toggle("Affichage X11 (programmes graphiques)", isOn: $session.x11)
                Toggle("Compression", isOn: $session.compression)
                TextField("Exécuter la commande", text: $session.command, prompt: Text("Shell de connexion"))
                Toggle("Ne pas quitter après la commande", isOn: $session.keepOpen).disabled(session.command.isEmpty)
                file("Clé privée", $session.keyPath, "Agent ou clés par défaut")
            }
            Section {
                Toggle("Navigateur de fichiers SFTP", isOn: $session.browser)
                Toggle("Suivre le dossier du terminal", isOn: $session.followFolder).disabled(!session.browser)
                Button("Réglages SSH experts…") { expert = true }
            }
            log
        case .rdp:
            Section("Session") {
                Toggle("Console d'administration", isOn: $session.admin)
                TextField("Programme à lancer", text: $session.program, prompt: Text("Bureau complet"))
                Toggle("Partager le presse-papiers (texte)", isOn: $session.clipboard)
                Toggle("Reconnexion automatique", isOn: $session.reconnect)
            }
            Section("Ressources locales") {
                HStack {
                    TextField("Dossier partagé", text: $session.driveFolder, prompt: Text("Aucun"))
                    Button("Choisir…") { let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; if p.runModal() == .OK, let u = p.url { session.driveFolder = u.path } }
                }
                Picker("Son", selection: $session.audio) { ForEach(RDPAudio.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
            }
            Section("Affichage") {
                Picker("Résolution", selection: $session.resolution) {
                    Text("Adapter à l'onglet").tag("")
                    ForEach(["1024x768", "1280x720", "1280x1024", "1440x900", "1600x900", "1680x1050", "1920x1080", "1920x1200", "2560x1440", "3840x2160"], id: \.self) { Text($0).tag($0) }
                }
                Picker("Zoom", selection: $session.zoom) { Text("Automatique").tag(0); ForEach([100, 125, 150, 175, 200, 250, 300], id: \.self) { Text("\($0) %").tag($0) } }.disabled(!session.resolution.isEmpty)
                Toggle("Fond d'écran", isOn: $session.wallpaper)
                Toggle("Lissage des polices", isOn: $session.smoothFonts)
            }
            Section("Sécurité et passerelle RDP") {
                Toggle("Authentification réseau (NLA)", isOn: $session.nla).help("À laisser active, sauf pour un serveur ancien")
                TextField("Passerelle RDP", text: $session.gateway, prompt: Text("passerelle.exemple.fr"))
                TextField("Utilisateur de la passerelle", text: $session.gatewayUser, prompt: Text("Le même que pour le serveur"))
            }
        case .vnc:
            Section {
                Toggle("Regarder sans agir", isOn: $session.viewOnly)
                Toggle("Partager le presse-papiers (texte)", isOn: $session.clipboard)
            }
            Section { warning("VNC ne chiffre pas l'image ni la saisie. Hors d'un réseau de confiance, indiquez une passerelle SSH dans l'onglet Réseau.") }
        case .telnet:
            Section { warning("Telnet n'est pas chiffré : mots de passe compris, tout peut être lu en chemin. Préférez SSH, ou une passerelle SSH dans l'onglet Réseau.") }
            log
        case .mosh:
            Section {
                file("Clé privée", $session.keyPath, "Agent ou clés par défaut")
                TextField("Exécuter la commande", text: $session.command, prompt: Text("Shell de connexion"))
                Text("Mosh doit être installé sur ce Mac (brew install mosh) et sur le serveur.").font(.caption).foregroundStyle(.secondary)
            }
            log
        case .sftp:
            Section {
                file("Clé privée", $session.keyPath, "Agent ou clés par défaut")
                Toggle("Compression", isOn: $session.compression)
                Button("Réglages SSH experts…") { expert = true }
            }
        case .ftp:
            Section {
                Toggle("Exiger le chiffrement (FTPS explicite)", isOn: $session.tls)
                if !session.tls { warning("Sans chiffrement, le mot de passe circule en clair.") }
            }
        case .s3:
            Section {
                TextField("Région", text: $session.region, prompt: Text("us-east-1"))
                Toggle("Connexion chiffrée (HTTPS)", isOn: $session.tls)
            }
        case .web: Section { Text("La page s'ouvre dans un onglet, avec le moteur de Safari.").foregroundStyle(.secondary) }
        case .serial:
            Section {
                Picker("Bits de données", selection: $session.dataBits) { Text("8").tag(8); Text("7").tag(7) }
                Picker("Bits d'arrêt", selection: $session.stopBits) { Text("1").tag(1); Text("2").tag(2) }
                Picker("Parité", selection: $session.parity) { ForEach(Parity.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                Picker("Contrôle de flux", selection: $session.flow) { ForEach(FlowControl.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
            }
            log
        case .shell: log
        }
    }
    private func warning(_ s: String) -> some View { Label(s, systemImage: "exclamationmark.triangle.fill").font(.callout).foregroundStyle(.orange) }
    private var log: some View { Section { Toggle("Enregistrer la sortie dans ~/Library/Logs/Passerelle", isOn: $session.log) } }

    // MARK: réseau et signet

    @ViewBuilder private var network: some View {
        Section(session.kind.usesSSH ? "Passerelle SSH (rebonds)" : "Passerelle SSH") {
            TextField("Rebonds", text: $session.jumpHosts, prompt: Text("utilisateur@passerelle:22,autre@passerelle2"))
            if !session.kind.usesSSH {
                Text("Si ce champ est rempli, Passerelle ouvre d'abord un tunnel SSH, puis s'y connecte.").font(.caption).foregroundStyle(.secondary)
                file("Clé privée", $session.keyPath, "Agent ou clés par défaut")
            }
        }
        if session.kind.usesSSH || !session.jumpHosts.isEmpty {
            Section("Proxy") {
                Picker("Type", selection: $session.proxy) { ForEach(ProxyKind.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                if session.proxy != .none {
                    TextField("Hôte", text: $session.proxyHost)
                    TextField("Port", value: $session.proxyPort, format: .number.grouping(.never))
                }
            }
        }
        if session.kind == .ssh {
            Section("Tunnels ouverts à la connexion") {
                ForEach($session.tunnels) { $t in
                    HStack {
                        TunnelFields(tunnel: $t)
                        Button("Retirer le tunnel", systemImage: "minus.circle") { session.tunnels.removeAll { $0.id == t.id } }.labelStyle(.iconOnly).buttonStyle(.borderless)
                    }
                }
                Button("Ajouter un tunnel") { session.tunnels.append(Tunnel()) }
            }
        }
    }
    @ViewBuilder private var bookmark: some View {
        Section {
            TextField("Nom de la session", text: $session.name, prompt: Text(session.title))
            TextField("Dossier", text: $session.folder, prompt: Text("Production/Web"))
            IconPicker(session: $session)
            Picker("Couleur de l'onglet", selection: $session.color) { Text("Aucune").tag(""); ForEach(tabColors, id: \.0) { Text($0.0).tag($0.0) } }
            TextField("Commentaires", text: $session.comment, axis: .vertical).lineLimit(3...6)
        }
    }
    private func file(_ label: String, _ path: Binding<String>, _ prompt: String) -> some View { FileField(label: label, path: path, prompt: prompt) }
}

struct FileField: View {
    let label: String
    @Binding var path: String
    let prompt: String
    var body: some View {
        HStack {
            TextField(label, text: $path, prompt: Text(prompt))
            Button("Choisir…") {
                let p = NSOpenPanel(); p.showsHiddenFiles = true; p.directoryURL = .homeDirectory.appending(path: ".ssh")
                if p.runModal() == .OK, let u = p.url { path = u.path }
            }
        }
    }
}

struct ExpertSSH: View {
    @Binding var session: Session
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section("Authentification") {
                    Toggle("Utiliser l'agent SSH", isOn: $session.agent)
                    Toggle("Transmettre l'agent au serveur", isOn: $session.agentForwarding).disabled(!session.agent)
                    FileField(label: "Certificat", path: $session.certificatePath, prompt: "Aucun")
                }
                Section("Protocole (vide = choix d'OpenSSH, séparer par des virgules)") {
                    TextField("Échange de clés", text: $session.kex, prompt: Text("curve25519-sha256"))
                    TextField("Clés d'hôte", text: $session.hostKeys, prompt: Text("ssh-ed25519"))
                    TextField("Chiffrements", text: $session.ciphers, prompt: Text("aes256-gcm@openssh.com"))
                    TextField("Maintien de la connexion (secondes, 0 = non)", value: $session.keepAlive, format: .number.grouping(.never))
                }
            }.formStyle(.grouped)
            HStack { Spacer(); Button("OK") { dismiss() }.keyboardShortcut(.defaultAction) }.padding()
        }.frame(width: 560, height: 430)
    }
}
