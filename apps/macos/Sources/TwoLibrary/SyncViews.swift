import AppKit
import SwiftUI

/// A choice in a segmented control.
struct Choice: Hashable {
    let value: String
    let title: String
}

let directionChoices = [
    Choice(value: "both", title: "Both ways"),
    Choice(value: "rekordbox_to_djay", title: "rekordbox → djay"),
    Choice(value: "djay_to_rekordbox", title: "djay → rekordbox"),
]

/// A native segmented control over string values; `set` runs off the main
/// update so the control stays responsive.
struct Segmented: View {
    @EnvironmentObject var model: AppModel
    let value: String
    let choices: [Choice]
    let set: (String) async -> Void

    var body: some View {
        Picker("", selection: Binding(get: { value }, set: { v in Task { await set(v) } })) {
            ForEach(choices, id: \.self) { c in Text(c.title).tag(c.value) }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .fixedSize()
        .disabled(model.busy != nil)
    }
}

struct SyncView: View {
    @EnvironmentObject var model: AppModel
    @Binding var pane: Pane?
    @State private var selected: Set<String> = []
    @State private var showSuggestions = false
    @State private var showMatching = false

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

                HStack(spacing: 14) {
                    sideTile("rekordbox", summary: model.syncPlan?.scan.rekordbox, running: model.status.rekordbox_running, tint: .blue, receives: receives("rekordbox"))
                    sideTile("djay", summary: model.syncPlan?.scan.djay, running: model.status.djay_running, tint: .purple, receives: receives("djay"))
                }
                .fixedSize(horizontal: false, vertical: true)

                SyncSettingsCard()

                if let r = model.syncResult { resultCard(r) }

                if let p = model.syncPlan {
                    if !p.plan.conflicts.isEmpty { decisionsCard(p) }
                    changesCard(p)
                    if !p.plan.blocked.isEmpty { waitingCard(p.plan.blocked) }
                    matchingCard(p.scan)
                    if !p.plan.notes.isEmpty {
                        DisclosureGroup("Details (\(p.plan.notes.count))") {
                            VStack(alignment: .leading, spacing: 4) {
                                ForEach(p.plan.notes, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
                            }
                        }
                        .padding(.horizontal, 4)
                    }
                } else if model.syncResult == nil {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to see what would change. Nothing is written until you press Sync.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }.primaryAction(large: false).disabled(model.busy != nil)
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

    /// Does `side` receive cues or playlists with the current directions?
    func receives(_ side: String) -> Bool {
        let blocked = side == "rekordbox" ? "rekordbox_to_djay" : "djay_to_rekordbox"
        return model.cueDirection != blocked || model.playlistDirection != blocked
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
            let rows = scan.suggestion_list ?? []
            DisclosureGroup(isExpanded: Binding(get: { showMatching || scan.matched == 0 }, set: { showMatching = $0 })) {
                VStack(alignment: .leading, spacing: 10) {
                Toggle("Also match tracks with the same title, artist and length (for files stored in different places)", isOn: Binding(
                    get: { model.config?.match_by_metadata ?? true },
                    set: { v in Task { await model.setMatchByMetadata(v) } }
                ))
                .toggleStyle(.switch)
                .controlSize(.small)
                if let e = scan.explanation {
                    Label(e, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.orange).textSelection(.enabled)
                }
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
                .padding(.top, 6)
            } label: {
                Text(rows.isEmpty ? "Matching options" : "Matching options · \(rows.count) possible matches to check")
                    .font(.subheadline)
            }
        }
    }


    // MARK: decisions

    func decisionsCard(_ p: SidePlanResult) -> some View {
        let cues = p.plan.conflicts.filter(\.isCues).count
        let lists = p.plan.conflicts.count - cues
        let parts = [cues > 0 ? "\(cues.formatted()) cues" : nil, lists > 0 ? "\(lists.formatted()) playlists" : nil].compactMap { $0 }
        return Card(title: "\(p.plan.conflicts.count.formatted()) need your decision", symbol: "exclamationmark.triangle.fill", tint: .orange) {
            Text("\(parts.joined(separator: " and ")) are different in each app, and TwoLibrary cannot tell which is right. Choose a winner for all of them in What to sync, or decide each one yourself. Everything else can sync now.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button { pane = .conflicts } label: { Label("Decide one by one…", systemImage: "checklist") }
                .primaryAction(large: false)
        }
    }

    // MARK: changes

    func changesCard(_ p: SidePlanResult) -> some View {
        let ops = p.ops_view
        let undecided = !p.plan.conflicts.isEmpty
        let waiting = !p.plan.blocked.isEmpty
        let title: String
        if !ops.isEmpty {
            title = "\(ops.count.formatted()) changes ready"
        } else if undecided {
            title = "Waiting for your decisions"
        } else if waiting {
            title = "Nothing to write"
        } else if p.scan.matched == 0 {
            title = "Nothing to sync yet"
        } else {
            title = "Everything is in sync"
        }
        let settled = ops.isEmpty && !undecided && !waiting
        return Card(title: title, symbol: settled ? "checkmark.circle" : "square.and.arrow.down.on.square", tint: settled ? .green : .accentColor) {
            if ops.isEmpty {
                Text(emptyText(p, undecided: undecided, waiting: waiting)).foregroundStyle(.secondary)
            }
            ForEach(["djay", "rekordbox"], id: \.self) { target in
                let into = ops.filter { ($0.target == "djay") == (target == "djay") }
                if !into.isEmpty { opsGroup(target, into) }
            }
            if !p.plan.held.isEmpty {
                Label("\(p.plan.held.count.formatted()) changes are not copied because of the directions in What to sync.", systemImage: "arrow.left.arrow.right")
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                if let w = writeBlocker(p) {
                    Label(w, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.orange)
                }
                Spacer()
                if ops.isEmpty {
                    if settled && p.scan.matched > 0 {
                        Button("Remember as in sync") { Task { await model.applySync() } }.secondaryAction().disabled(model.busy != nil)
                    }
                    Button { } label: { Label("Sync", systemImage: "arrow.triangle.2.circlepath") }
                        .primaryAction()
                        .disabled(true)
                        .help("Nothing to write right now")
                } else {
                    Button { Task { await model.applySync() } } label: { Label("Sync \(ops.count.formatted()) changes", systemImage: "arrow.triangle.2.circlepath") }
                        .primaryAction()
                        .disabled(model.busy != nil || writeBlocker(p) != nil)
                }
            }
        }
    }

    func emptyText(_ p: SidePlanResult, undecided: Bool, waiting: Bool) -> String {
        if undecided { return "Decide the differences above; what they lead to appears here." }
        if waiting { return "Everything that can be copied is in step. A few things can't be copied; see Left out below." }
        if p.scan.matched == 0 { return "No track is in both apps yet, so there is nothing to copy. Pair tracks below, or check that both apps use the same music files." }
        let cues = "The \(p.scan.matched.formatted()) tracks in both apps have the same cues"
        return p.scan.playlists_paired > 0 ? cues + ", and the playlists in both apps match." : cues + "."
    }

    /// "Into djay Pro — 164 playlists · 230 cue changes", expandable.
    func opsGroup(_ target: String, _ ops: [OpView]) -> some View {
        let cues = ops.filter(\.isCues).count
        let lists = ops.count - cues
        let parts = [lists > 0 ? "\(lists.formatted()) playlist changes" : nil, cues > 0 ? "\(cues.formatted()) tracks with cue changes" : nil].compactMap { $0 }
        return DisclosureGroup {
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
            HStack {
                Text("Into \(target == "djay" ? "djay Pro" : "rekordbox")").font(.subheadline.weight(.semibold))
                Text(parts.joined(separator: " · ")).font(.subheadline).foregroundStyle(.secondary)
            }
        }
    }

    /// Changes that cannot be written, grouped by reason.
    func waitingCard(_ blocked: [PlanBlocked]) -> some View {
        let groups = Dictionary(grouping: blocked, by: \.reason).sorted { $0.value.count > $1.value.count }
        return Card(title: "Left out (\(blocked.count.formatted()))", symbol: "info.circle") {
            ForEach(groups, id: \.key) { g in
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(Array(g.value.prefix(100).enumerated()), id: \.offset) { _, b in
                            Text("\(b.target == "djay" ? "djay" : "rekordbox"): \(b.summary)").font(.caption)
                        }
                        if g.value.count > 100 { Text("and \((g.value.count - 100).formatted()) more").font(.caption).foregroundStyle(.secondary) }
                    }
                    .padding(.top, 2)
                } label: {
                    HStack(alignment: .firstTextBaseline) {
                        Text(g.key).fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        Text(g.value.count.formatted()).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    func writeBlocker(_ p: SidePlanResult) -> String? {
        let targets = Set(p.ops_view.map { $0.target == "djay" ? "djay" : "rekordbox" })
        if targets.contains("rekordbox") && model.status.rekordbox_running == true { return "Quit rekordbox first." }
        if targets.contains("djay") && model.status.djay_running == true { return "Quit djay Pro first." }
        return nil
    }

    /// The same failure for many changes is shown once, with a count.
    func failureGroups(_ failed: [[String]]) -> [(reason: String, count: Int, example: String)] {
        var order: [String] = []
        var groups: [String: (Int, String)] = [:]
        for f in failed {
            let reason = f.count > 1 ? f[1...].joined(separator: ": ") : (f.first ?? "")
            let what = f.count > 1 ? f[0] : ""
            if let g = groups[reason] { groups[reason] = (g.0 + 1, g.1) } else { order.append(reason); groups[reason] = (1, what) }
        }
        return order.map { (reason: $0, count: groups[$0]!.0, example: groups[$0]!.1) }
    }

    func resultCard(_ r: SyncApplyReport) -> some View {
        Card(title: r.failed.isEmpty ? "Sync complete" : "Some changes were not written", symbol: r.failed.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill", tint: r.failed.isEmpty ? .green : .orange) {
            Text("\(r.applied.count) changes written to \(r.sides_written.isEmpty ? "nothing" : r.sides_written.joined(separator: " and ")).")
            ForEach(failureGroups(r.failed), id: \.reason) { g in
                VStack(alignment: .leading, spacing: 2) {
                    Text(g.reason).foregroundStyle(.red).font(.callout).textSelection(.enabled)
                    Text(g.count == 1 ? g.example : "\(g.count) changes, such as \(g.example)").font(.caption).foregroundStyle(.secondary)
                }
            }
            if !r.backups.isEmpty { Text("Backup: \(r.backups.joined(separator: ", "))").font(.caption).foregroundStyle(.secondary).textSelection(.enabled) }
            Button("Compare again") { Task { await model.planSync() } }.secondaryAction()
        }
    }
}

/// Directions for cues and playlists, and who wins where they differ before
/// the first sync.
struct SyncSettingsCard: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        Card(title: "What to sync", symbol: "slider.horizontal.3") {
            Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 12) {
                GridRow {
                    rowLabel("Cues and loops", "Hot cues, memory cues and loops")
                    Segmented(value: model.cueDirection, choices: directionChoices) { await model.setDirection(cues: $0) }
                }
                GridRow {
                    rowLabel("Playlists", "Playlists and the tracks in them")
                    Segmented(value: model.playlistDirection, choices: directionChoices) { await model.setDirection(playlists: $0) }
                }
                if model.cueDirection == "both" || model.playlistDirection == "both" {
                    GridRow {
                        Divider().gridCellColumns(2)
                    }
                    GridRow {
                        Text("Where the apps differ and were never synced")
                            .font(.subheadline.weight(.semibold))
                            .gridCellColumns(2)
                    }
                }
                if model.cueDirection == "both" {
                    GridRow {
                        rowLabel("Cues", "A pad with a different cue in each app")
                        Segmented(value: model.firstSyncCues, choices: [
                            Choice(value: "ask", title: "Ask me"),
                            Choice(value: "rekordbox", title: "rekordbox wins"),
                            Choice(value: "djay", title: "djay wins"),
                        ]) { await model.setFirstSync(cues: $0) }
                    }
                }
                if model.playlistDirection == "both" {
                    GridRow {
                        rowLabel("Playlists", "Merge keeps every track from both apps")
                        Segmented(value: model.firstSyncPlaylists, choices: [
                            Choice(value: "ask", title: "Ask me"),
                            Choice(value: "rekordbox", title: "rekordbox wins"),
                            Choice(value: "djay", title: "djay wins"),
                            Choice(value: "merge", title: "Merge both"),
                        ]) { await model.setFirstSync(playlists: $0) }
                    }
                }
            }
            if model.cueDirection != "both" || model.playlistDirection != "both" {
                Text("One way: the first app's version is copied wherever they differ.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    func rowLabel(_ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(title).font(.body.weight(.medium))
            Text(detail).font(.caption).foregroundStyle(.secondary)
        }
        .frame(minWidth: 170, alignment: .leading)
    }
}

struct ConflictsView: View {
    @EnvironmentObject var model: AppModel
    @Binding var pane: Pane?
    /// Choices not saved yet: conflict id -> "rekordbox" or "djay".
    @State private var choices: [String: String] = [:]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PageHeader(title: "Conflicts", subtitle: "Cues and playlists that are different in each app, where TwoLibrary cannot tell which is right. Pick a version for each, then save; nothing is written until you sync.")
                if let p = model.syncPlan {
                    let all = p.plan.conflicts
                    if all.isEmpty {
                        Card(title: "No conflicts", symbol: "checkmark.circle.fill", tint: .green) {
                            Text("Nothing needs a decision.").foregroundStyle(.secondary)
                            if !p.ops_view.isEmpty {
                                Button("Go to Sync (\(p.ops_view.count.formatted()) changes ready)") { pane = .sync }.secondaryAction()
                            }
                        }
                    } else {
                        let cues = all.filter(\.isCues)
                        let lists = all.filter { !$0.isCues }
                        if !cues.isEmpty { group("Cues and loops", "music.note", cues) }
                        if !lists.isEmpty { group("Playlists", "music.note.list", lists) }
                    }
                } else {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to find what needs a decision. Nothing is written.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }.primaryAction(large: false).disabled(model.busy != nil)
                    }
                }
            }
            .padding(24)
            .glassGroup()
        }
        .safeAreaInset(edge: .bottom) {
            if !choices.isEmpty { saveBar }
        }
        .toolbar {
            ToolbarItem {
                Button { Task { await model.planSync() } } label: { Label("Compare", systemImage: "arrow.clockwise") }
                    .help("Read both libraries again and compare")
            }
        }
        .task { if model.syncPlan == nil { await model.planSync() } }
        .onChange(of: model.syncPlan?.plan.plan_id) { _ in
            let open = Set(model.syncPlan?.plan.conflicts.map(\.id) ?? [])
            choices = choices.filter { open.contains($0.key) }
        }
    }

    func group(_ title: String, _ symbol: String, _ items: [PlanConflict]) -> some View {
        let decided = items.filter { choices[$0.id] != nil }.count
        return Card(title: "\(title) (\(items.count.formatted()))", symbol: symbol) {
            HStack {
                Text("\(decided.formatted()) of \(items.count.formatted()) chosen").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("All rekordbox") { for c in items { choices[c.id] = "rekordbox" } }.secondaryAction().controlSize(.small)
                Button("All djay") { for c in items { choices[c.id] = "djay" } }.secondaryAction().controlSize(.small)
                Button("Clear") { for c in items { choices[c.id] = nil } }.secondaryAction().controlSize(.small).disabled(decided == 0)
            }
            Divider()
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(items.prefix(500)) { c in
                    ConflictRow(conflict: c, choice: Binding(get: { choices[c.id] }, set: { choices[c.id] = $0 }))
                    if c.id != items.prefix(500).last?.id { Divider() }
                }
            }
            if items.count > 500 {
                Text("Showing the first 500. Save these and the rest appear.").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    var saveBar: some View {
        HStack(spacing: 10) {
            Image(systemName: "checklist").foregroundStyle(.secondary)
            Text("\(choices.count.formatted()) choices not saved yet")
            Spacer()
            Button("Discard") { choices = [:] }.secondaryAction()
            Button("Save and review changes") {
                let c = choices
                Task {
                    await model.resolve(c)
                    choices = [:]
                    pane = .sync
                }
            }
            .primaryAction(large: false)
            .disabled(model.busy != nil)
        }
        .padding(12)
        .glassPanel(cornerRadius: 16)
        .padding(.horizontal, 24)
        .padding(.bottom, 12)
    }
}

/// One conflict: what it is, and each app's version as a button to keep.
struct ConflictRow: View {
    let conflict: PlanConflict
    @Binding var choice: String?

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(conflict.title).lineLimit(1).truncationMode(.middle).help(conflict.title)
                if !conflict.isInitial {
                    Text(conflict.description).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            option("rekordbox", conflict.rekordbox_text)
            option("djay", conflict.djay_text)
        }
        .padding(.vertical, 6)
    }

    @ViewBuilder
    func option(_ side: String, _ text: String?) -> some View {
        let on = choice == side
        let content = VStack(alignment: .leading, spacing: 0) {
            Text(side == "djay" ? "djay Pro" : "rekordbox").font(.caption2)
            Text(text ?? "—").font(.callout).monospacedDigit().lineLimit(1).truncationMode(.tail)
        }
        .frame(width: 150, alignment: .leading)
        if on {
            Button { choice = nil } label: { content }
                .primaryAction(large: false)
                .help("Keeping this version (click again to undo)")
        } else {
            Button { choice = side } label: { content }
                .secondaryAction()
                .controlSize(.small)
                .help("Keep the \(side == "djay" ? "djay Pro" : "rekordbox") version")
        }
    }
}
