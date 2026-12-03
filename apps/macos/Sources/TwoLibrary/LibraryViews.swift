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
                    Text("\(lib.tracks.count) tracks · \(lib.tracks.filter(\.matched).count) in both apps · \(lib.playlists.count) playlists")
                        .foregroundStyle(.secondary)
                }
                Text(lib.write_status).font(.caption).foregroundStyle(.secondary)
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

struct SyncView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text("Sync rekordbox and djay").font(.title2.bold())
                    Spacer()
                    Button { Task { await model.copyDiagnostics() } } label: { Label(model.diagnosticsCopied ? "Diagnostics copied" : "Copy diagnostics", systemImage: "doc.on.clipboard") }
                        .help("Copies a report of how both libraries are structured (no passphrases, no cue data) to send to the developer")
                    Button { Task { await model.planSync() } } label: { Label("Compare now", systemImage: "arrow.triangle.2.circlepath") }
                }
                Text("TwoLibrary compares hot cues, loops and playlists in both apps. Close the app that will receive changes first; every write makes a verified backup.")
                    .foregroundStyle(.secondary)
                if let r = model.syncResult {
                    Card(title: r.failed.isEmpty ? "Changes written" : "Some changes were not written", symbol: r.failed.isEmpty ? "checkmark.circle" : "exclamationmark.triangle") {
                        Text("\(r.applied.count) changes written to \(r.sides_written.isEmpty ? "nothing" : r.sides_written.joined(separator: " and ")).")
                        ForEach(r.failed, id: \.self) { f in Text(f.joined(separator: ": ")).foregroundStyle(.red).font(.callout) }
                        if !r.backups.isEmpty { Text("Backups: \(r.backups.joined(separator: ", "))").font(.caption).foregroundStyle(.secondary).textSelection(.enabled) }
                    }
                }
                if let p = model.syncPlan {
                    FoundCard(scan: p.scan)
                    Card(title: p.ops_view.isEmpty ? (p.scan.matched == 0 ? "Nothing to compare yet" : "No differences in the \(p.scan.matched) shared tracks") : "\(p.ops_view.count) changes ready", symbol: "list.bullet") {
                        ForEach(p.ops_view) { o in
                            HStack(alignment: .top) {
                                Image(systemName: "arrow.right").foregroundStyle(.secondary)
                                VStack(alignment: .leading) {
                                    Text("\(o.target == "djay" ? "djay" : "rekordbox"): \(o.summary)")
                                    Text(o.reason).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                        HStack {
                            Spacer()
                            Button(p.ops_view.isEmpty ? "Save this as in sync" : "Write \(p.ops_view.count) changes") { Task { await model.applySync() } }
                                .buttonStyle(.borderedProminent)
                                .disabled(model.busy != nil)
                        }
                    }
                    if !p.plan.conflicts.isEmpty {
                        Card(title: "\(p.plan.conflicts.count) conflicts", symbol: "exclamationmark.triangle") {
                            ForEach(p.plan.conflicts) { c in Text(c.description) }
                            HStack {
                                Text("Before the first sync you can pick which app wins:").font(.callout)
                                Button("Use rekordbox") { Task { await model.planSync(initialSource: "rekordbox") } }
                                Button("Use djay") { Task { await model.planSync(initialSource: "djay") } }
                            }
                        }
                    }
                    if !p.plan.blocked.isEmpty || !p.plan.held.isEmpty {
                        Card(title: "Waiting", symbol: "clock") {
                            ForEach(p.plan.blocked + p.plan.held) { b in
                                VStack(alignment: .leading) {
                                    Text("\(b.target): \(b.summary)")
                                    Text(b.reason).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    if !p.plan.notes.isEmpty {
                        DisclosureGroup("Details (\(p.plan.notes.count))") {
                            ForEach(p.plan.notes, id: \.self) { Text($0).font(.caption) }
                        }
                    }
                } else if model.syncResult == nil {
                    Text("Press Compare now to see what differs.").foregroundStyle(.secondary)
                }
            }
            .padding(20)
        }
        .task { if model.syncPlan == nil { await model.planSync() } }
    }
}

struct ConflictsView: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Conflicts").font(.title2.bold())
            Text("The same cue or playlist was changed differently in both apps. Choose which version to keep; it is written the next time you sync.").foregroundStyle(.secondary)
            if model.conflicts.isEmpty {
                Label("No conflicts", systemImage: "checkmark.circle").foregroundStyle(.green)
                Spacer()
            } else {
                List(model.conflicts) { c in
                    HStack {
                        Text(c.conflict.description)
                        Spacer()
                        Button("Keep rekordbox") { Task { await model.resolve(c.id, keep: "rekordbox") } }
                        Button("Keep djay") { Task { await model.resolve(c.id, keep: "djay") } }
                    }
                }
            }
        }
        .padding(20)
        .task { await model.refreshConflicts() }
    }
}

struct BackupsView: View {
    @EnvironmentObject var model: AppModel
    @State private var pending: BackupEntry?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Backups").font(.title2.bold())
            Text("TwoLibrary backs up a library before every write. Restoring puts that copy back (the app must be closed); your current files are saved first.").foregroundStyle(.secondary)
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
        .padding(20)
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
    @State private var rbKey = ""
    @State private var olKey = ""

    var body: some View {
        Form {
            if let c = model.config {
                Section("Sync") {
                    Toggle("Write changes to rekordbox and djay (testing mode)", isOn: Binding(get: { c.experimental_writes }, set: { v in Task { await model.setConfig(["experimental_writes": v]) } }))
                    Toggle("Sync automatically when an app quits", isOn: Binding(get: { c.auto_sync }, set: { v in Task { await model.setConfig(["auto_sync": v]) } }))
                    Picker("Direction", selection: Binding(get: { c.direction }, set: { v in Task { await model.setConfig(["direction": v]) } })) {
                        Text("Both ways").tag("both")
                        Text("rekordbox → djay").tag("rekordbox_to_djay")
                        Text("djay → rekordbox").tag("djay_to_rekordbox")
                    }
                    Toggle("Create playlists that exist in one app only", isOn: Binding(get: { c.create_missing_playlists }, set: { v in Task { await model.setConfig(["create_missing_playlists": v]) } }))
                    Toggle("Performance Lock (no writes or scans while you play)", isOn: Binding(get: { c.performance_lock }, set: { v in Task { await model.setConfig(["performance_lock": v]) } }))
                }
                Section("Libraries") {
                    LabeledContent("rekordbox") {
                        HStack { Text(c.rekordbox_db ?? "Not found").lineLimit(1).truncationMode(.middle).foregroundStyle(.secondary); Button("Choose…") { model.chooseLibrary("rekordbox_db") } }
                    }
                    LabeledContent("djay Pro") {
                        HStack { Text(c.djay_db ?? "Not found").lineLimit(1).truncationMode(.middle).foregroundStyle(.secondary); Button("Choose…") { model.chooseLibrary("djay_db") } }
                    }
                }
                Section("General") {
                    Toggle("Open TwoLibrary at login", isOn: Binding(get: { c.start_at_login }, set: { v in Task { await model.setConfig(["start_at_login": v]) } }))
                }
            }
            Section("Database passphrases (advanced)") {
                Text("TwoLibrary already knows the standard passphrases. Only fill these in if AlphaTheta changes them.").font(.caption).foregroundStyle(.secondary)
                SecureField("rekordbox master.db", text: $rbKey)
                SecureField("USB OneLibrary", text: $olKey)
                HStack {
                    Button("Save") {
                        if !rbKey.isEmpty { Keychain.set("rekordbox", rbKey) }
                        if !olKey.isEmpty { Keychain.set("onelibrary", olKey) }
                        rbKey = ""; olKey = ""
                    }
                    Button("Use built-in passphrases") { Keychain.remove("rekordbox"); Keychain.remove("onelibrary") }
                }
            }
        }
        .formStyle(.grouped)
        .task { await model.refreshConfig() }
    }
}

struct MenuBarContent: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("\(model.status.label) — \(model.status.message)")
        Divider()
        Button("Open TwoLibrary") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        Button("Convert USB stick…") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        Divider()
        Button("Open rekordbox") { model.switchTo("rekordbox") }
        Button("Open djay Pro") { model.switchTo("djay") }
        Divider()
        Toggle("Sync automatically", isOn: Binding(get: { model.config?.auto_sync ?? false }, set: { v in Task { await model.setConfig(["auto_sync": v]) } }))
        Toggle("Performance Lock", isOn: Binding(get: { model.config?.performance_lock ?? false }, set: { v in Task { await model.setConfig(["performance_lock": v]) } }))
        Divider()
        Button("Quit TwoLibrary") { model.stopAgent(); NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}

/// What TwoLibrary read from each app and how the two libraries lined up.
struct FoundCard: View {
    let scan: ScanSummary

    var body: some View {
        Card(title: "What TwoLibrary found", symbol: "magnifyingglass") {
            Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 4) {
                GridRow {
                    Text("")
                    Text("Tracks").bold()
                    Text("Cues").bold()
                    Text("Playlists").bold()
                }
                GridRow {
                    Text("rekordbox \(scan.rekordbox.app_version ?? "")")
                    Text("\(scan.rekordbox.tracks)")
                    Text("\(scan.rekordbox.cues)")
                    Text("\(scan.rekordbox.playlists)")
                }
                GridRow {
                    Text("djay \(scan.djay.app_version ?? "")")
                    Text("\(scan.djay.tracks)")
                    Text("\(scan.djay.cues)")
                    Text("\(scan.djay.playlists)")
                }
            }
            .monospacedDigit()
            Text("\(scan.matched) tracks are in both apps · \(scan.playlists_paired) playlists paired · \(scan.unmatched_rekordbox) only in rekordbox · \(scan.unmatched_djay) only in djay" + (scan.ambiguous > 0 ? " · \(scan.ambiguous) ambiguous" : ""))
            if let e = scan.explanation {
                Label(e, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange)
            }
            if !scan.sample_unmatched_rekordbox.isEmpty || !scan.sample_unmatched_djay.isEmpty {
                DisclosureGroup("Examples of tracks that did not match") {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(scan.sample_unmatched_rekordbox, id: \.self) { Text("rekordbox: \($0)").font(.caption.monospaced()).textSelection(.enabled) }
                        ForEach(scan.sample_unmatched_djay, id: \.self) { Text("djay: \($0)").font(.caption.monospaced()).textSelection(.enabled) }
                    }
                }
            }
            let warnings = scan.rekordbox.warnings.map { "rekordbox: \($0)" } + scan.djay.warnings.map { "djay: \($0)" }
            if !warnings.isEmpty {
                DisclosureGroup("Warnings (\(warnings.count))") {
                    ForEach(warnings, id: \.self) { Text($0).font(.caption) }
                }
            }
        }
    }
}
