import PasserelleCore
import SwiftUI

@MainActor func openNetwork(_ model: AppModel, _ open: OpenWindowAction, host: String? = nil) {
    if let h = host ?? (model.current?.x11 == nil ? model.current?.session.host : nil), !h.isEmpty, !h.contains("/") { model.networkHost = h }
    open(id: "network")
}

struct NetworkView: View {
    @Bindable var model: AppModel
    private enum Kind: String, CaseIterable { case ping = "Ping", route = "Traceroute", dns = "DNS", ports = "Ports" }
    private struct Row: Identifiable { let id = UUID(); let cells: [String]; var good: Bool? }
    @State private var kind = Kind.ping
    @AppStorage("networkPorts") private var ports = "22, 80, 443, 3389, 5900"
    @State private var rows: [Row] = []
    @State private var status = ""
    @State private var failed = false
    @State private var task: Task<Void, Never>?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 10) {
                Picker("Outil", selection: $kind) { ForEach(Kind.allCases, id: \.self) { Text($0.rawValue) } }.pickerStyle(.segmented).labelsHidden()
                HStack {
                    TextField("Nom ou adresse", text: $model.networkHost).textFieldStyle(.roundedBorder).focused($focused).onSubmit(start)
                    if kind == .ports { TextField("22, 80, 8000-8010", text: $ports).textFieldStyle(.roundedBorder).frame(width: 210).onSubmit(start).accessibilityLabel("Ports à tester") }
                    if task == nil { Button("Lancer", action: start).keyboardShortcut(.defaultAction).disabled(model.networkHost.isEmpty) }
                    else { ProgressView().controlSize(.small); Button("Arrêter") { task?.cancel() }.keyboardShortcut(.cancelAction) }
                }
            }.padding(12)
            Divider()
            List {
                if !rows.isEmpty { line(headers).foregroundStyle(.secondary).font(.caption) }
                ForEach(rows) { r in
                    HStack(spacing: 8) {
                        if let g = r.good { Image(systemName: g ? "checkmark.circle.fill" : "minus.circle.fill").foregroundStyle(g ? .green : .orange).accessibilityHidden(true) }
                        line(r.cells)
                    }
                }
            }.font(.system(size: 12).monospacedDigit()).textSelection(.enabled)
            if !status.isEmpty { Divider(); Text(status).font(.callout).foregroundStyle(failed ? .red : .secondary).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(10) }
        }.frame(minWidth: 480, minHeight: 320)
        .onChange(of: kind) { task?.cancel(); rows = []; status = "" }
        .onAppear { focused = true }.onDisappear { task?.cancel() }
    }
    private var headers: [String] {
        switch kind { case .ping: ["Paquet", "Temps"]; case .route: ["Étape", "Machine", "Temps"]; case .dns: ["Type", "Valeur", "Durée de vie"]; case .ports: ["Port", "État"] }
    }
    private func line(_ cells: [String]) -> some View {
        HStack { ForEach(Array(cells.enumerated()), id: \.offset) { i, c in Text(c).frame(width: i == 0 ? 70 : i == 2 ? 100 : nil, alignment: .leading).frame(maxWidth: i == 1 ? .infinity : nil, alignment: .leading) } }
    }
    private func ms(_ v: Double) -> String { v.formatted(.number.precision(.fractionLength(v < 10 ? 2 : 1))) + " ms" }

    private func start() {
        if task != nil { return }
        rows = []; status = ""; failed = false
        task = Task {
            do { try await work(try NetTools.host(model.networkHost)) } catch { if !Task.isCancelled { status = error.localizedDescription; failed = true } }
            task = nil
        }
    }
    private func work(_ host: String) async throws {
        switch kind {
        case .ping:
            var times: [Double] = [], sent = 0, other = ""
            let (exe, args) = NetTools.ping(host, count: 100)
            for try await l in NetTools.lines(exe, args) {
                if let p = NetTools.pingTime(l) { times.append(p.ms); sent = max(sent, p.sequence + 1); rows.append(Row(cells: ["\(p.sequence + 1)", ms(p.ms)], good: true)) }
                else if let m = l.firstMatch(of: #/^Request timeout for icmp_seq (\d+)/#) { sent = max(sent, (Int(m.1) ?? 0) + 1); rows.append(Row(cells: ["\(sent)", "sans réponse"], good: false)) }
                else if l.hasPrefix("ping") { other = l }
                if sent > 0 {
                    status = "\(times.count) réponse(s) sur \(sent), \(Int((1 - Double(times.count) / Double(sent)) * 100)) % de perte"
                    if let lo = times.min(), let hi = times.max() { status += " · min \(ms(lo)) · moyenne \(ms(times.reduce(0, +) / Double(times.count))) · max \(ms(hi))" }
                }
            }
            if sent == 0, !Task.isCancelled { status = other.contains("resolve") ? "Nom introuvable : \(host)" : other.isEmpty ? "Aucune réponse" : other; failed = true }
        case .route:
            let (exe, args) = NetTools.traceroute(host); var other = ""
            for try await l in NetTools.lines(exe, args) {
                if let h = NetTools.hop(l) { rows.append(Row(cells: ["\(h.number)", h.name, h.ms.map(ms) ?? "—"], good: h.ms != nil)) } else if !l.hasPrefix("traceroute to"), !l.hasPrefix("traceroute6 to") { other = l }
            }
            if rows.isEmpty, !Task.isCancelled { status = other.contains("unknown host") ? "Nom introuvable : \(host)" : other; failed = true } else { status = "\(rows.count) étape(s)" }
        case .dns:
            let found = try await NetTools.dns(host)
            rows = found.map { Row(cells: [$0.type, $0.value, $0.ttl + " s"]) }
            status = found.isEmpty ? "Aucun enregistrement trouvé." : "\(found.count) enregistrement(s)"
        case .ports:
            let list = try NetTools.ports(ports); var open = 0
            // Seize à la fois : assez rapide sans ressembler à une attaque.
            for start in stride(from: 0, to: list.count, by: 16) {
                let found = try await withThrowingTaskGroup(of: (Int, NetTools.PortState).self) { g in
                    for p in list[start..<min(start + 16, list.count)] { g.addTask { (p, try await NetTools.test(host, port: p)) } }
                    return try await g.reduce(into: []) { $0.append($1) }.sorted { $0.0 < $1.0 }
                }
                try Task.checkCancellation()
                open += found.count { $0.1 == .open }
                rows += found.map { Row(cells: ["\($0.0)", $0.1.rawValue], good: $0.1 == .open) }
                status = "\(open) port(s) ouvert(s) sur \(rows.count) testé(s)"
            }
        }
    }
}
