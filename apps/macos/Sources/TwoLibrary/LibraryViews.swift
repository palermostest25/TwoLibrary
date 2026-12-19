import AppKit
import SwiftUI

struct LibrariesView: View {
    @EnvironmentObject var model: AppModel
    @State private var side = "rekordbox"
    @State private var search = ""
    @State private var showPlaylists = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Picker("", selection: $side) {
                    Text("rekordbox").tag("rekordbox")
                    Text("djay Pro").tag("djay")
                }
                .pickerStyle(.segmented)
                .frame(width: 240)
                Picker("", selection: $showPlaylists) {
                    Text("Tracks").tag(false)
                    Text("Playlists").tag(true)
                }
                .pickerStyle(.segmented)
                .frame(width: 180)
                Spacer()
                TextField("Search", text: $search).textFieldStyle(.roundedBorder).frame(width: 220)
                Button { Task { await model.loadLibrary(side, force: true) } } label: { Image(systemName: "arrow.clockwise") }
                Menu("More") {
                    Button("Choose a different library…") { model.chooseLibrary(side == "djay" ? "djay_db" : "rekordbox_db") }
                    Button("Export rekordbox XML from this library…") { model.exportXML(from: side) }
                }
                .frame(width: 80)
            }
            if let lib = model.libraries[side] {
                HStack {
                    Text("\(lib.app) \(lib.app_version ?? "")").bold()
                    Text(lib.db_path).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Text("\(lib.tracks.count.formatted()) tracks · \(lib.tracks.filter(\.matched).count.formatted()) in both apps · \(lib.playlists.count.formatted()) playlists")
                        .foregroundStyle(.secondary)
                }
                if showPlaylists { playlists(lib) } else { tracks(lib) }
            } else if let e = model.libraryErrors[side] {
                VStack(alignment: .leading, spacing: 8) {
                    Label("Can’t read this library", systemImage: "xmark.octagon").font(.headline)
                    Text(e).textSelection(.enabled)
                    Button("Choose library…") { model.chooseLibrary(side == "djay" ? "djay_db" : "rekordbox_db") }
                }
                Spacer()
            } else {
                ProgressView("Reading library…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding(16)
        .task(id: side) { await model.loadLibrary(side) }
    }

    func filtered(_ lib: LibraryData) -> [TrackRow] {
        guard !search.isEmpty else { return lib.tracks }
        let q = search.lowercased()
        return lib.tracks.filter { $0.title.lowercased().contains(q) || $0.artist.lowercased().contains(q) || $0.album.lowercased().contains(q) }
    }

    func tracks(_ lib: LibraryData) -> some View {
        Table(filtered(lib)) {
            TableColumn("Title", value: \.title)
            TableColumn("Artist", value: \.artist)
            TableColumn("Time") { Text($0.duration).monospacedDigit() }.width(55)
            TableColumn("Cues") { Text($0.cueSummary).font(.caption.monospaced()).lineLimit(1).help($0.cueSummary) }
            TableColumn("Both apps") { t in
                Image(systemName: t.matched ? "link" : "minus").foregroundStyle(t.matched ? Color.accentColor : Color.secondary)
                    .help(t.matched ? "Also in the other app" : "Only in this app")
            }.width(70)
        }
    }

    func playlists(_ lib: LibraryData) -> some View {
        List {
            ForEach(lib.playlists.filter { search.isEmpty || $0.path.lowercased().contains(search.lowercased()) }) { p in
                DisclosureGroup {
                    ForEach(Array(p.entries.enumerated()), id: \.offset) { i, e in
                        Text("\(i + 1). \(e)").font(.callout)
                    }
                } label: {
                    HStack {
                        Image(systemName: p.kind == "folder" ? "folder" : (p.kind == "smart" ? "gearshape" : "music.note.list"))
                        Text(p.path)
                        Spacer()
                        if p.kind != "folder" { Text("\(p.entries.count)").foregroundStyle(.secondary) }
                        if let r = p.read_only_reason { Image(systemName: "lock").help(r) }
                    }
                }
            }
        }
    }
}

struct BackupsView: View {
    @EnvironmentObject var model: AppModel
    @State private var pending: BackupEntry?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            PageHeader(title: "Backups", subtitle: "TwoLibrary backs up a library before every write. Restoring puts that copy back (the app must be closed); your current files are saved first.")
            if model.backups.isEmpty {
                Text("No backups yet — they appear after the first write.").foregroundStyle(.secondary)
                Spacer()
            } else {
                Table(model.backups) {
                    TableColumn("Date") { Text($0.date.formatted(date: .abbreviated, time: .standard)) }
                    TableColumn("App") { Text($0.side == "djay" ? "djay Pro" : "rekordbox") }.width(90)
                    TableColumn("Size") { Text(bytes($0.size_bytes)) }.width(80)
                    TableColumn("") { b in
                        HStack {
                            Button("Show") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: b.dir)]) }
                            Button("Restore…") { pending = b }
                        }
                    }.width(150)
                }
            }
        }
        .padding(24)
        .task { await model.refreshBackups() }
        .confirmationDialog("Restore this backup?", isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } })) {
            Button("Restore", role: .destructive) { if let b = pending { Task { await model.restore(b) } } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The \(pending?.side == "djay" ? "djay" : "rekordbox") library goes back to how it was at this point. Quit that app first.")
        }
    }
}

struct SettingsView: View {
    @EnvironmentObject var model: AppModel
    @EnvironmentObject var updater: Updater
    @State private var rbKey = ""
    @State private var olKey = ""

    @State private var showAdvanced = false

    var body: some View {
        Form {
            if let c = model.config {
                Section {
                    Toggle(isOn: Binding(get: { c.auto_sync }, set: { v in Task { await model.setConfig(["auto_sync": v]) } })) {
                        Text("Sync automatically")
                        Text("When you quit rekordbox or djay, TwoLibrary syncs the changes you made in it.")
                    }
                    Toggle(isOn: Binding(get: { c.performance_lock }, set: { v in Task { await model.setConfig(["performance_lock": v]) } })) {
                        Text("Performance Lock")
                        Text("Pauses everything while you play: no reading, no writing. Also in the menu bar.")
                    }
                } header: {
                    Text("Syncing")
                } footer: {
                    Text("What to sync, and in which direction, is set on the Sync page.").font(.caption).foregroundStyle(.secondary)
                }
                Section("Libraries") {
                    libraryRow("rekordbox", c.rekordbox_db, key: "rekordbox_db")
                    libraryRow("djay Pro", c.djay_db, key: "djay_db")
                }
                Section("App") {
                    Toggle("Open TwoLibrary at login", isOn: Binding(get: { c.start_at_login }, set: { v in Task { await model.setConfig(["start_at_login": v], refreshStatus: false) } }))
                    if updater.isConfigured {
                        Toggle("Install updates automatically", isOn: $updater.automaticChecks)
                    }
                    LabeledContent("Version") {
                        HStack {
                            Text(appVersion).foregroundStyle(.secondary)
                            if updater.isConfigured {
                                Button("Check for Updates") { updater.checkForUpdates() }.disabled(!updater.canCheck)
                            }
                        }
                    }
                }
            }
            Section {
                DisclosureGroup("Advanced", isExpanded: $showAdvanced) {
                    Text("Database passphrases. TwoLibrary knows the standard ones; only fill these in if AlphaTheta changes them.").font(.caption).foregroundStyle(.secondary)
                    SecureField("rekordbox master.db", text: $rbKey)
                    SecureField("USB OneLibrary", text: $olKey)
                    HStack {
                        Button("Save") {
                            if !rbKey.isEmpty { Keychain.set("rekordbox", rbKey) }
                            if !olKey.isEmpty { Keychain.set("onelibrary", olKey) }
                            rbKey = ""; olKey = ""
                            model.restartAgent()
                        }
                        Button("Use built-in passphrases") {
                            Keychain.remove("rekordbox")
                            Keychain.remove("onelibrary")
                            model.restartAgent()
                        }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
        .task { await model.refreshConfig() }
    }

    func libraryRow(_ name: String, _ path: String?, key: String) -> some View {
        LabeledContent(name) {
            HStack {
                Text(path ?? "Not found").lineLimit(1).truncationMode(.middle).foregroundStyle(.secondary).help(path ?? "")
                Button("Change…") { model.chooseLibrary(key) }
            }
        }
    }

    private var appVersion: String {
        let info = Bundle.main.infoDictionary ?? [:]
        let v = info["CFBundleShortVersionString"] as? String ?? "?"
        let b = info["CFBundleVersion"] as? String ?? "?"
        return "\(v) (\(b))"
    }
}

struct MenuBarContent: View {
    @EnvironmentObject var model: AppModel
    @EnvironmentObject var updater: Updater
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("\(model.status.label) — \(model.status.message)")
        Divider()
        Button("Open TwoLibrary") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        Button("Sync rekordbox ⇄ djay…") {
            model.pane = .sync
            openWindow(id: "main")
            NSApp.activate(ignoringOtherApps: true)
        }
        if model.conflictCount > 0 {
            Button("Decide \(model.conflictCount) conflicts…") {
                model.pane = .conflicts
                openWindow(id: "main")
                NSApp.activate(ignoringOtherApps: true)
            }
        }
        Button("Convert USB stick…") {
            model.pane = .usb
            openWindow(id: "main")
            NSApp.activate(ignoringOtherApps: true)
        }
        Divider()
        Button("Open rekordbox") { model.switchTo("rekordbox") }
        Button("Open djay Pro") { model.switchTo("djay") }
        Divider()
        Toggle("Sync automatically", isOn: Binding(get: { model.config?.auto_sync ?? false }, set: { v in Task { await model.setConfig(["auto_sync": v]) } }))
        Toggle("Performance Lock", isOn: Binding(get: { model.config?.performance_lock ?? false }, set: { v in Task { await model.setPerformanceLock(v) } }))
        Divider()
        Button("Check for Updates…") { updater.checkForUpdates() }.disabled(!updater.canCheck)
        Button("Quit TwoLibrary") { model.stopAgent(); NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}
