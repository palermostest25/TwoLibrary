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
    @Binding var pane: Pane?
    @State private var selected: Set<String> = []
    @State private var showSuggestions = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PageHeader(title: "Sync", subtitle: "Hot cues, loops and playlists between rekordbox and djay Pro. Every write is backed up first.") {
                    Menu {
                        Button { Task { await model.copyDiagnostics() } } label: { Label(model.diagnosticsCopied ? "Diagnostics copied" : "Copy diagnostics", systemImage: "doc.on.clipboard") }
                        Button { model.exportXML(from: "djay") } label: { Label("Export djay as rekordbox XML…", systemImage: "square.and.arrow.up") }
                    } label: { Image(systemName: "ellipsis.circle") }
                        .menuStyle(.borderlessButton)
                        .fixedSize()
                }

                directionStrip

                if let r = model.syncResult { resultCard(r) }

                if let p = model.syncPlan {
                    // Decisions and the Sync button first; the long list of
                    // possible track matches goes below them.
                    let initial = p.plan.conflicts.filter(\.isInitial)
                    let later = p.plan.conflicts.filter { !$0.isInitial }
                    if !initial.isEmpty {
                        FirstSyncCard(conflicts: initial) { side in Task { await model.planSync(initialSource: side) } }
                    }
                    if !later.isEmpty {
                        Card(title: "\(later.count) changed in both apps", symbol: "exclamationmark.triangle.fill", tint: .orange) {
                            Text("These cues or playlists were changed differently in both apps since the last sync. Choose a version for each; everything else can sync now.")
                                .foregroundStyle(.secondary)
                            Button("Review conflicts") { pane = .conflicts }.secondaryAction()
                        }
                    }
                    changesCard(p)
                    matchingCard(p.scan)
                    if !p.plan.blocked.isEmpty || !p.plan.held.isEmpty {
                        Card(title: "Not written (\(p.plan.blocked.count + p.plan.held.count))", symbol: "pause.circle") {
                            ForEach((p.plan.blocked + p.plan.held).prefix(100)) { b in
                                VStack(alignment: .leading) {
                                    Text("\(b.target == "djay" ? "djay" : "rekordbox"): \(b.summary)")
                                    Text(b.reason).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    if !p.plan.notes.isEmpty {
                        DisclosureGroup("Details (\(p.plan.notes.count))") {
                            ForEach(p.plan.notes, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
                        }
                        .padding(.horizontal, 4)
                    }
                } else if model.syncResult == nil {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to see what would change. Nothing is written until you press Sync.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }.primaryAction()
                    }
                }
            }
            .padding(24)
            .glassGroup()
        }
        .toolbar {
            ToolbarItem {
                Button { Task { await model.planSync() } } label: { Label("Compare", systemImage: "arrow.clockwise") }
                    .help("Read both libraries again and compare")
            }
        }
        .task { if model.syncPlan == nil { await model.planSync() } }
        .onChange(of: model.syncPlan?.plan.plan_id) { _ in
            // Pre-select suggestions that are the only candidate on both sides.
            let rows = model.syncPlan?.scan.suggestion_list ?? []
            selected = Set(rows.filter { !$0.reason.contains("more than one") }.map(\.id))
        }
    }

    // MARK: direction

    var direction: String { model.config?.direction ?? "both" }

    var directionStrip: some View {
        HStack(spacing: 14) {
            sideTile("rekordbox", summary: model.syncPlan?.scan.rekordbox, running: model.status.rekordbox_running, tint: .blue, receives: direction != "rekordbox_to_djay")
            VStack(spacing: 8) {
                directionButton("both", "Both ways", "arrow.left.arrow.right")
                directionButton("rekordbox_to_djay", "rekordbox → djay", "arrow.right")
                directionButton("djay_to_rekordbox", "djay → rekordbox", "arrow.left")
            }
            .frame(width: 190)
            sideTile("djay", summary: model.syncPlan?.scan.djay, running: model.status.djay_running, tint: .purple, receives: direction != "djay_to_rekordbox")
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    func directionButton(_ value: String, _ title: String, _ symbol: String) -> some View {
        let on = direction == value
        return Button { Task { await model.setDirection(value) } } label: {
            Label(title, systemImage: symbol)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 6)
                .padding(.horizontal, 10)
                .foregroundStyle(on ? Color.white : Color.primary)
                .background {
                    if on { Capsule().fill(Color.accentColor) }
                }
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .glassPanel(cornerRadius: 20, interactive: true)
        .help(value == "both" ? "Changes made in either app go to the other" : "Only changes made in the first app are copied; it also wins the first comparison")
    }

    func sideTile(_ side: String, summary: SideSummary?, running: Bool?, tint: Color, receives: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Image(systemName: side == "djay" ? "opticaldisc" : "music.note").font(.title2).foregroundStyle(tint)
                VStack(alignment: .leading, spacing: 0) {
                    Text(side == "djay" ? "djay Pro" : "rekordbox").font(.title3.weight(.semibold))
                    Text(summary?.app_version.map { "Version \($0)" } ?? " ").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                RunningBadge(running: running)
            }
            HStack(spacing: 22) {
                CountStat(value: summary?.tracks ?? 0, label: "tracks")
                CountStat(value: summary?.cues ?? 0, label: "cues")
                CountStat(value: summary?.playlists ?? 0, label: "playlists")
            }
            if running == true && receives {
                Label("Quit \(side == "djay" ? "djay" : "rekordbox") before syncing so it can receive changes", systemImage: "exclamationmark.circle")
                    .font(.caption).foregroundStyle(.orange)
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .glassPanel(tint: tint)
    }

    // MARK: matching

    func matchingCard(_ scan: ScanSummary) -> some View {
        Card(title: "Tracks in both apps", symbol: "link") {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(scan.matched.formatted()).font(.system(size: 34, weight: .semibold)).monospacedDigit()
                VStack(alignment: .leading) {
                    Text("matched").font(.headline)
                    if !scan.matchedBreakdown.isEmpty { Text(scan.matchedBreakdown).font(.caption).foregroundStyle(.secondary) }
                }
                Spacer()
                VStack(alignment: .trailing, spacing: 2) {
                    Text("\(scan.unmatched_rekordbox.formatted()) only in rekordbox").font(.caption).foregroundStyle(.secondary)
                    Text("\(scan.unmatched_djay.formatted()) only in djay").font(.caption).foregroundStyle(.secondary)
                    Text("\(scan.playlists_paired) playlists paired").font(.caption).foregroundStyle(.secondary)
                }
            }
            Toggle("Also match tracks with the same title, artist and length (for files stored in different places)", isOn: Binding(
                get: { model.config?.match_by_metadata ?? true },
                set: { v in Task { await model.setMatchByMetadata(v) } }
            ))
            .toggleStyle(.switch)
            .controlSize(.small)
            if let e = scan.explanation {
                Label(e, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange).textSelection(.enabled)
            }
            let rows = scan.suggestion_list ?? []
            if !rows.isEmpty {
                Divider()
                HStack {
                    Text("\(rows.count) possible matches — check the ones that are the same recording").font(.subheadline.weight(.medium))
                    Spacer()
                    Button("Select all") { selected = Set(rows.map(\.id)) }.secondaryAction().controlSize(.small)
                    Button("Select none") { selected = [] }.secondaryAction().controlSize(.small)
                    Button("Pair \(selected.count)") { Task { await model.pair(rows.filter { selected.contains($0.id) }) } }
                        .primaryAction(large: false)
                        .disabled(selected.isEmpty)
                }
                DisclosureGroup(showSuggestions ? "Hide the list" : "Show the list (\(selected.count) selected)", isExpanded: $showSuggestions) {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(rows.prefix(300)) { r in
                            Toggle(isOn: Binding(get: { selected.contains(r.id) }, set: { v in if v { selected.insert(r.id) } else { selected.remove(r.id) } })) {
                                VStack(alignment: .leading, spacing: 1) {
                                    Text("rekordbox  \(r.rekordbox_label)").font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                                    Text("djay       \(r.djay_label)").font(.caption.monospaced()).lineLimit(1).truncationMode(.middle)
                                    if r.reason.contains("more than one") { Text(r.reason).font(.caption2).foregroundStyle(.orange) }
                                }
                            }
                            .toggleStyle(.checkbox)
                        }
                    }
                    .padding(.top, 4)
                }
            }
            if !scan.sample_unmatched_rekordbox.isEmpty || !scan.sample_unmatched_djay.isEmpty {
                DisclosureGroup("Examples of tracks only in one app") {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(scan.sample_unmatched_rekordbox, id: \.self) { Text("rekordbox: \($0)").font(.caption.monospaced()).textSelection(.enabled) }
                        ForEach(scan.sample_unmatched_djay, id: \.self) { Text("djay: \($0)").font(.caption.monospaced()).textSelection(.enabled) }
                    }
                }
            }
            let warnings = scan.rekordbox.warnings.map { "rekordbox: \($0)" } + scan.djay.warnings.map { "djay: \($0)" }
            if !warnings.isEmpty {
                DisclosureGroup("Notes from reading the libraries (\(warnings.count))") {
                    ForEach(warnings, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
                }
            }
        }
    }

    // MARK: changes

    func changesCard(_ p: SidePlanResult) -> some View {
        let intoRB = p.ops_view.filter { $0.target != "djay" }
        let intoDJ = p.ops_view.filter { $0.target == "djay" }
        let undecided = !p.plan.conflicts.isEmpty
        let title = p.ops_view.isEmpty
            ? (undecided ? "Waiting for your decision" : (p.scan.matched == 0 ? "Nothing to sync yet" : "Everything is in sync"))
            : "\(p.ops_view.count.formatted()) changes ready"
        let settled = p.ops_view.isEmpty && !undecided
        return Card(title: title, symbol: settled ? "checkmark.circle" : "square.and.arrow.down.on.square", tint: settled ? .green : .accentColor) {
            if p.ops_view.isEmpty && undecided {
                Text("Decide the conflicts above; the changes they lead to appear here.").foregroundStyle(.secondary)
            } else if p.ops_view.isEmpty {
                Text(p.scan.matched == 0
                     ? "No track is in both apps yet, so there is nothing to copy. Pair tracks above, or check that both apps use the same music files."
                     : "The \(p.scan.matched.formatted()) shared tracks have the same cues and playlists in both apps.")
                    .foregroundStyle(.secondary)
            }
            if let w = model.initialWinner {
                HStack {
                    Label("\(w == "djay" ? "djay Pro" : "rekordbox") wins where the apps differ at this first sync", systemImage: "flag.checkered")
                        .font(.callout).foregroundStyle(.secondary)
                    Button("Change") { Task { await model.clearInitialWinner() } }.secondaryAction().controlSize(.small)
                }
            }
            if !intoRB.isEmpty { opsGroup("Into rekordbox", intoRB) }
            if !intoDJ.isEmpty { opsGroup("Into djay Pro", intoDJ) }
            HStack {
                if let w = writeBlocker(p) {
                    Label(w, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.orange)
                }
                Spacer()
                if p.ops_view.isEmpty {
                    if p.scan.matched > 0 && !undecided {
                        Button("Remember as in sync") { Task { await model.applySync() } }.secondaryAction().disabled(model.busy != nil)
                    }
                } else {
                    Button { Task { await model.applySync() } } label: { Label("Sync \(p.ops_view.count.formatted()) changes", systemImage: "arrow.triangle.2.circlepath") }
                        .primaryAction()
                        .disabled(model.busy != nil || writeBlocker(p) != nil)
                }
            }
        }
    }

    func writeBlocker(_ p: SidePlanResult) -> String? {
        if model.config?.experimental_writes == false && model.config?.writes_consented == false {
            return "Writing is turned off in Settings."
        }
        let targets = Set(p.ops_view.map { $0.target == "djay" ? "djay" : "rekordbox" })
        if targets.contains("rekordbox") && model.status.rekordbox_running == true { return "Quit rekordbox first." }
        if targets.contains("djay") && model.status.djay_running == true { return "Quit djay Pro first." }
        return nil
    }

    func opsGroup(_ title: String, _ ops: [OpView]) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(ops.prefix(250)) { o in
                    VStack(alignment: .leading, spacing: 1) {
                        Text(o.summary)
                        Text(o.reason).font(.caption).foregroundStyle(.secondary)
                    }
                }
                if ops.count > 250 { Text("and \((ops.count - 250).formatted()) more").foregroundStyle(.secondary) }
            }
            .padding(.top, 4)
        } label: {
            Text("\(title) — \(ops.count.formatted())").font(.subheadline.weight(.semibold))
        }
    }

    func resultCard(_ r: SyncApplyReport) -> some View {
        Card(title: r.failed.isEmpty ? "Sync complete" : "Some changes were not written", symbol: r.failed.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill", tint: r.failed.isEmpty ? .green : .orange) {
            Text("\(r.applied.count) changes written to \(r.sides_written.isEmpty ? "nothing" : r.sides_written.joined(separator: " and ")).")
            ForEach(r.failed, id: \.self) { f in Text(f.joined(separator: ": ")).foregroundStyle(.red).font(.callout) }
            if !r.backups.isEmpty { Text("Backup: \(r.backups.joined(separator: ", "))").font(.caption).foregroundStyle(.secondary).textSelection(.enabled) }
            Button("Compare again") { Task { await model.planSync() } }.secondaryAction()
        }
    }
}

struct ConflictsView: View {
    @EnvironmentObject var model: AppModel
    @Binding var pane: Pane?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PageHeader(title: "Conflicts", subtitle: "Cues and playlists that differ between the apps where TwoLibrary cannot tell which is right. Choose which version to keep; it is written the next time you sync.")
                if let p = model.syncPlan {
                    let initial = p.plan.conflicts.filter(\.isInitial)
                    let later = p.plan.conflicts.filter { !$0.isInitial }
                    if p.plan.conflicts.isEmpty {
                        Card(title: "No conflicts", symbol: "checkmark.circle.fill", tint: .green) {
                            Text("Nothing needs a decision.").foregroundStyle(.secondary)
                            if !p.ops_view.isEmpty {
                                Button("Go to Sync (\(p.ops_view.count.formatted()) changes ready)") { pane = .sync }.secondaryAction()
                            }
                        }
                    }
                    if !initial.isEmpty {
                        FirstSyncCard(conflicts: initial) { side in
                            pane = .sync
                            Task { await model.planSync(initialSource: side) }
                        }
                    }
                    if !later.isEmpty {
                        Card(title: "Changed in both apps (\(later.count))", symbol: "exclamationmark.triangle.fill", tint: .orange) {
                            VStack(spacing: 0) {
                                ForEach(later) { c in
                                    HStack(spacing: 8) {
                                        Text(c.description).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                                        Button("Keep rekordbox") { Task { await model.resolve(c.id, keep: "rekordbox") } }
                                            .secondaryAction().controlSize(.small)
                                        Button("Keep djay") { Task { await model.resolve(c.id, keep: "djay") } }
                                            .secondaryAction().controlSize(.small)
                                    }
                                    .padding(.vertical, 8)
                                    if c.id != later.last?.id { Divider() }
                                }
                            }
                            .disabled(model.busy != nil)
                        }
                    }
                } else {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to find what needs a decision. Nothing is written.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }.primaryAction().disabled(model.busy != nil)
                    }
                }
            }
            .padding(24)
            .glassGroup()
        }
        .toolbar {
            ToolbarItem {
                Button { Task { await model.planSync() } } label: { Label("Compare", systemImage: "arrow.clockwise") }
                    .help("Read both libraries again and compare")
            }
        }
        .task { if model.syncPlan == nil { await model.planSync() } }
    }
}

/// Differences found the first time a cue or playlist is compared: there is
/// no earlier sync to tell which app changed it, so one app wins them all.
struct FirstSyncCard: View {
    @EnvironmentObject var model: AppModel
    let conflicts: [PlanConflict]
    let choose: (String) -> Void

    var body: some View {
        Card(title: "First sync: which app wins?", symbol: "flag.checkered", tint: .orange) {
            Text("\(conflicts.count.formatted()) cues or playlists differ between the apps and have never been synced, so TwoLibrary cannot tell which one is newer. Choose the app whose version is copied to the other. After this sync, only what changed is copied, and anything changed in both apps is listed for you to decide one by one.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button { choose("rekordbox") } label: { Label("rekordbox wins", systemImage: "music.note") }
                    .secondaryAction()
                    .controlSize(.large)
                Button { choose("djay") } label: { Label("djay Pro wins", systemImage: "opticaldisc") }
                    .secondaryAction()
                    .controlSize(.large)
            }
            .disabled(model.busy != nil)
            DisclosureGroup("Show the differences") {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(conflicts.prefix(300)) { c in Text(c.description).font(.caption).textSelection(.enabled) }
                    if conflicts.count > 300 { Text("and \((conflicts.count - 300).formatted()) more").font(.caption).foregroundStyle(.secondary) }
                }
                .padding(.top, 4)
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

    var body: some View {
        Form {
            if let c = model.config {
                Section("Sync") {
                    Toggle("Match tracks by title, artist and length when file locations differ", isOn: Binding(get: { c.match_by_metadata ?? true }, set: { v in Task { await model.setConfig(["match_by_metadata": v]) } }))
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
                Section("Updates") {
                    if updater.isConfigured {
                        Toggle("Check for updates automatically", isOn: $updater.automaticChecks)
                        LabeledContent("Version") {
                            HStack {
                                Text(appVersion).foregroundStyle(.secondary)
                                Button("Check now") { updater.checkForUpdates() }.disabled(!updater.canCheck)
                            }
                        }
                    } else {
                        Text("This build does not check for updates.").foregroundStyle(.secondary)
                    }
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
        .scrollContentBackground(.hidden)
        .task { await model.refreshConfig() }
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
        Button("Convert USB stick…") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        Divider()
        Button("Open rekordbox") { model.switchTo("rekordbox") }
        Button("Open djay Pro") { model.switchTo("djay") }
        Divider()
        Toggle("Sync automatically", isOn: Binding(get: { model.config?.auto_sync ?? false }, set: { v in Task { await model.setConfig(["auto_sync": v]) } }))
        Toggle("Performance Lock", isOn: Binding(get: { model.config?.performance_lock ?? false }, set: { v in Task { await model.setConfig(["performance_lock": v]) } }))
        Divider()
        Button("Check for Updates…") { updater.checkForUpdates() }.disabled(!updater.canCheck)
        Button("Quit TwoLibrary") { model.stopAgent(); NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}
