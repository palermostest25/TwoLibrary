import AppKit
import SwiftUI

enum Pane: String, CaseIterable, Identifiable, Hashable {
    case home = "Home"
    case usb = "USB Converter"
    case libraries = "Libraries"
    case sync = "Sync"
    case conflicts = "Conflicts"
    case backups = "Backups"
    case settings = "Settings"
    var id: String { rawValue }
    var symbol: String {
        switch self {
        case .home: return "house"
        case .usb: return "externaldrive"
        case .libraries: return "music.note.list"
        case .sync: return "arrow.triangle.2.circlepath"
        case .conflicts: return "exclamationmark.triangle"
        case .backups: return "clock.arrow.circlepath"
        case .settings: return "gearshape"
        }
    }
}

struct MainWindow: View {
    @EnvironmentObject var model: AppModel
    @State private var pane: Pane? = {
        // TWOLIBRARY_START_PANE=usb opens a specific page (used by the CI UI test).
        if let want = ProcessInfo.processInfo.environment["TWOLIBRARY_START_PANE"]?.lowercased() {
            return Pane.allCases.first { $0.rawValue.lowercased().hasPrefix(want) } ?? .home
        }
        return .home
    }()

    var body: some View {
        NavigationSplitView {
            List(selection: $pane) {
                ForEach(Pane.allCases) { p in
                    NavigationLink(value: p) {
                        Label(p.rawValue, systemImage: p.symbol)
                            .badge(p == .conflicts ? model.conflictCount : 0)
                    }
                }
            }
            .navigationSplitViewColumnWidth(min: 170, ideal: 190)
            .safeAreaInset(edge: .bottom) {
                if let b = model.busy {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text(b).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                    .padding(8)
                }
            }
        } detail: {
            Group {
                switch pane ?? .home {
                case .home: HomeView(pane: $pane)
                case .usb: USBConverterView()
                case .libraries: LibrariesView()
                case .sync: SyncView(pane: $pane)
                case .conflicts: ConflictsView(pane: $pane)
                case .backups: BackupsView()
                case .settings: SettingsView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .pageBackground()
            .navigationTitle((pane ?? .home).rawValue)
        }
        .frame(minWidth: 960, minHeight: 640)
        .alert("TwoLibrary", isPresented: Binding(get: { model.errorMessage != nil }, set: { if !$0 { model.errorMessage = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(model.errorMessage ?? "")
        }
    }
}

struct Card<Content: View>: View {
    let title: String
    let symbol: String
    var tint: Color? = nil
    @ViewBuilder var content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(title, systemImage: symbol).font(.headline).foregroundStyle(tint ?? .primary)
            content
        }
        .padding(18)
        // maxHeight lets cards side by side share one height (see HomeView);
        // in a scroll view it has no effect.
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .glassPanel(tint: tint)
    }
}

struct HomeView: View {
    @EnvironmentObject var model: AppModel
    @Binding var pane: Pane?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                // Status hero
                HStack(spacing: 16) {
                    Image(systemName: model.status.symbol)
                        .font(.system(size: 44, weight: .medium))
                        .foregroundStyle(model.status.tint)
                        .symbolRenderingMode(.hierarchical)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(model.status.label).font(.largeTitle.weight(.semibold))
                        Text(model.status.message).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if model.status.state == "conflict" {
                        Button { pane = .sync } label: {
                            Label("Open Sync", systemImage: "arrow.triangle.2.circlepath")
                        }
                        .secondaryAction()
                        .controlSize(.large)
                        Button { pane = .conflicts } label: {
                            Label("Decide…", systemImage: "exclamationmark.triangle")
                        }
                        .primaryAction()
                    } else {
                        Button { pane = .sync } label: {
                            Label("Sync rekordbox ⇄ djay", systemImage: "arrow.triangle.2.circlepath")
                        }
                        .primaryAction()
                    }
                }
                .padding(22)
                .glassPanel(cornerRadius: 24, tint: model.status.tint)

                // Same height side by side, whatever the length of each path.
                HStack(alignment: .top, spacing: 16) {
                    AppCard(name: "rekordbox", side: "rekordbox", path: model.config?.rekordbox_db, running: model.status.rekordbox_running)
                    AppCard(name: "djay Pro", side: "djay", path: model.config?.djay_db, running: model.status.djay_running)
                }
                .fixedSize(horizontal: false, vertical: true)

                Card(title: "USB sticks", symbol: "externaldrive") {
                    if model.volumes.isEmpty {
                        Text("Plug in a USB stick exported from djay Pro (OneLibrary). It appears here automatically, ready to convert for older Pioneer players.").foregroundStyle(.secondary)
                    } else {
                        ForEach(model.volumes) { v in
                            HStack {
                                Image(systemName: v.converted ? "checkmark.seal.fill" : (v.has_onelibrary ? "externaldrive.fill" : "externaldrive"))
                                    .font(.title2)
                                    .foregroundStyle(v.converted ? .green : .accentColor)
                                VStack(alignment: .leading) {
                                    Text(v.name).bold()
                                    Text(v.stateText).font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                if v.has_onelibrary {
                                    Button(v.converted ? "Open" : "Convert…") {
                                        pane = .usb
                                        Task { await model.select(volume: v.path) }
                                    }
                                    .secondaryAction()
                                }
                            }
                        }
                    }
                }
                HStack(spacing: 12) {
                    Button { model.switchTo("rekordbox") } label: { Label("Switch to rekordbox", systemImage: "arrow.right.circle") }
                        .secondaryAction()
                        .help("Waits for djay to quit, syncs, then opens rekordbox")
                    Button { model.switchTo("djay") } label: { Label("Switch to djay Pro", systemImage: "arrow.right.circle") }
                        .secondaryAction()
                        .help("Waits for rekordbox to quit, syncs, then opens djay Pro")
                }
            }
            .padding(24)
            .glassGroup()
        }
        .toolbar {
            ToolbarItem {
                Button { Task { await model.refreshStatus(); await model.refreshVolumes() } } label: { Label("Refresh", systemImage: "arrow.clockwise") }
            }
        }
    }
}

struct AppCard: View {
    @EnvironmentObject var model: AppModel
    let name: String
    let side: String
    let path: String?
    let running: Bool?

    var body: some View {
        Card(title: name, symbol: side == "djay" ? "opticaldisc" : "music.note", tint: side == "djay" ? .purple : .blue) {
            if let p = path {
                Text(p).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle).textSelection(.enabled).help(p)
                Spacer(minLength: 0)
                HStack {
                    RunningBadge(running: running)
                    Spacer()
                    Button("Change…") { model.chooseLibrary(side == "djay" ? "djay_db" : "rekordbox_db") }.secondaryAction().controlSize(.small)
                }
            } else {
                Text("No \(name) library found in the usual place.").foregroundStyle(.secondary)
                Button("Choose library…") { model.chooseLibrary(side == "djay" ? "djay_db" : "rekordbox_db") }.secondaryAction()
            }
        }
    }
}
