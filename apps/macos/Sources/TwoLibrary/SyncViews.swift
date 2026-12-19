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
    Choice(value: "off", title: "Off"),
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
        .disabled(model.busy != nil)
    }
}

struct SyncView: View {
    @EnvironmentObject var model: AppModel
    @State private var selected: Set<String> = []
    @State private var showSuggestions = false
    @State private var showMatching = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PageHeader(title: "Sync", subtitle: "Hot cues, loops and playlists between rekordbox and djay Pro. Every write is backed up first.") {
                    Menu {
                        Button { Task { await model.copyDiagnostics() } } label: {
                            Label(model.diagnosticsCopied ? "Diagnostics copied" : "Copy diagnostics", systemImage: "doc.on.clipboard")
                        }
                        Button { Task { await model.resetDecisions() } } label: {
                            Label("Reset saved conflict decisions", systemImage: "arrow.counterclockwise")
                        }
                        Divider()
                        Button { model.exportXML(from: "djay") } label: {
                            Label("Export djay as rekordbox XML…", systemImage: "square.and.arrow.up")
                        }
                    } label: { Image(systemName: "ellipsis.circle") }
                        .menuStyle(.borderlessButton)
                        .fixedSize()
                }

                if model.isLocked {
                    PerformanceLockBanner()
                }

                HStack(spacing: 14) {
                    sideTile("rekordbox", summary: model.syncPlan?.scan.rekordbox, running: model.status.rekordbox_running, tint: .blue, receives: receives("rekordbox"))
                    sideTile("djay", summary: model.syncPlan?.scan.djay, running: model.status.djay_running, tint: .purple, receives: receives("djay"))
                }
                .fixedSize(horizontal: false, vertical: true)

                SyncSettingsCard()

                if let r = model.syncResult { resultCard(r) }

                if let p = model.syncPlan {
                    let repairs = p.ops_view.filter(\.isRepair)
                    if !repairs.isEmpty {
                        repairBanner(repairs.count)
                    }
                    if !p.plan.conflicts.isEmpty { decisionsCard(p) }
                    changesCard(p)
                    let issues = p.plan.blocked.filter { !$0.isPermanentLimit }
                    let limits = p.plan.blocked.filter(\.isPermanentLimit)
                    if !issues.isEmpty {
                        blockedCard(title: "Needs attention (\(issues.count.formatted()))", symbol: "exclamationmark.triangle.fill", tint: .orange, items: issues)
                    }
                    if !limits.isEmpty {
                        limitsCard(limits)
                    }
                    matchingCard(p.scan)
                    if !p.plan.notes.isEmpty {
                        DisclosureGroup("Notes (\(p.plan.notes.count))") {
                            VStack(alignment: .leading, spacing: 4) {
                                ForEach(p.plan.notes, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
                            }
                            .padding(.top, 4)
                        }
                        .padding(.horizontal, 4)
                    }
                } else if model.syncResult == nil && !model.isLocked {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to see what would change. Nothing is written until you press Sync.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }
                            .primaryAction(large: false)
                            .disabled(model.busy != nil)
                    }
                }
            }
            .padding(24)
            .glassGroup()
        }
        .toolbar {
            ToolbarItem {
                Button { Task { await model.planSync() } } label: { Label("Compare", systemImage: "arrow.clockwise") }
                    .disabled(model.busy != nil || model.isLocked)
                    .help("Read both libraries again and compare")
            }
        }
        .task {
            if model.syncPlan == nil && !model.isLocked {
                await model.planSync()
            }
        }
        .onChange(of: model.syncPlan?.plan.plan_id) { _ in
            // Pre-select suggestions that are the only candidate on both sides.
            let rows = model.syncPlan?.scan.suggestion_list ?? []
            selected = Set(rows.filter { !$0.reason.contains("more than one") }.map(\.id))
            if model.syncPlan?.scan.matched == 0 {
                showMatching = true
            }
        }
    }

    /// Does `side` receive cues or playlists with the current directions?
    func receives(_ side: String) -> Bool {
        let wants = side == "rekordbox" ? "djay_to_rekordbox" : "rekordbox_to_djay"
        let cues = model.cueDirection == "both" || model.cueDirection == wants
        let lists = model.playlistDirection == "both" || model.playlistDirection == wants
        return cues || lists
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
                CountStat(value: summary?.tracks, label: "tracks")
                CountStat(value: summary?.cues, label: "cues")
                CountStat(value: summary?.playlists, label: "playlists")
            }
            if side == "djay", let unlisted = summary?.unlisted, unlisted > 0 {
                Label(
                    "\(unlisted.formatted()) \(unlisted == 1 ? "playlist" : "playlists") saved earlier \(unlisted == 1 ? "is" : "are") not linked in djay’s sidebar yet",
                    systemImage: "wrench.and.screwdriver"
                )
                    .font(.caption).foregroundStyle(.orange)
            } else if side == "djay", let incomplete = summary?.incomplete_playlists, incomplete > 0 {
                Label(
                    "\(incomplete.formatted()) \(incomplete == 1 ? "playlist needs" : "playlists need") track links updated in djay Pro",
                    systemImage: "wrench.and.screwdriver"
                )
                    .font(.caption).foregroundStyle(.orange)
            }
            if running == true && receives {
                Label("Quit \(side == "djay" ? "djay Pro" : "rekordbox") before syncing so it can receive changes", systemImage: "exclamationmark.circle")
                    .font(.caption).foregroundStyle(.orange)
            }
        }
        .padding(18)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .glassPanel(tint: tint)
    }

    func repairBanner(_ count: Int) -> some View {
        let word = count == 1 ? "playlist" : "playlists"
        return Card(title: "Reconnect \(count.formatted()) \(word) in djay Pro", symbol: "wrench.and.screwdriver.fill", tint: .blue) {
            Text("An earlier TwoLibrary sync saved \(count == 1 ? "this playlist" : "these playlists") to djay’s database without all of djay’s browser or track links, so djay either hid \(count == 1 ? "it" : "them") or showed blank rows. Pressing Sync below reconnects \(count == 1 ? "it" : "them") in place without duplicating anything.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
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
                    Text("\(scan.playlists_paired.formatted()) playlists paired").font(.caption).foregroundStyle(.secondary)
                }
            }
            let rows = scan.suggestion_list ?? []
            DisclosureGroup(isExpanded: $showMatching) {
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
            Text("\(parts.joined(separator: " and ")) differ between rekordbox and djay Pro. Pick a default winner in What to sync, or decide each one yourself. Everything else can sync right now.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button { model.pane = .conflicts } label: { Label("Decide one by one…", systemImage: "checklist") }
                .primaryAction(large: false)
        }
    }

    // MARK: changes

    func changesCard(_ p: SidePlanResult) -> some View {
        let ops = p.ops_view
        let repairs = ops.filter(\.isRepair).count
        let undecided = !p.plan.conflicts.isEmpty
        let actionableIssues = p.plan.blocked.filter { !$0.isPermanentLimit }
        let hasIssues = !actionableIssues.isEmpty || p.scan.djay.index_problem != nil
        let bothOff = model.cueDirection == "off" && model.playlistDirection == "off"
        let title: String
        if !ops.isEmpty {
            title = repairs == ops.count
                ? "\(repairs.formatted()) \(repairs == 1 ? "playlist" : "playlists") ready to reconnect"
                : "\(ops.count.formatted()) \(ops.count == 1 ? "change" : "changes") ready"
        } else if bothOff {
            title = "Sync is turned off"
        } else if undecided {
            title = "Waiting for your decisions"
        } else if hasIssues {
            title = "Nothing ready to write"
        } else if p.scan.matched == 0 {
            title = "Nothing to sync yet"
        } else {
            title = "Everything is in sync"
        }
        let settled = ops.isEmpty && !undecided && !hasIssues && !bothOff && p.scan.matched > 0
        let buttonTitle: String
        if ops.isEmpty {
            buttonTitle = "Sync"
        } else if repairs == ops.count {
            buttonTitle = "Reconnect \(repairs.formatted()) \(repairs == 1 ? "playlist" : "playlists")"
        } else {
            buttonTitle = "Sync \(ops.count.formatted()) \(ops.count == 1 ? "change" : "changes")"
        }
        return Card(title: title, symbol: settled ? "checkmark.circle.fill" : "square.and.arrow.down.on.square", tint: settled ? .green : .accentColor) {
            if ops.isEmpty {
                Text(emptyText(p, undecided: undecided, hasIssues: hasIssues, bothOff: bothOff)).foregroundStyle(.secondary)
            }
            ForEach(["djay", "rekordbox"], id: \.self) { target in
                let into = ops.filter { ($0.target == "djay") == (target == "djay") }
                if !into.isEmpty { opsGroup(target, into) }
            }
            if !p.plan.held.isEmpty {
                Label("\(p.plan.held.count.formatted()) changes are kept one-way based on What to sync.", systemImage: "arrow.right")
                    .font(.caption).foregroundStyle(.secondary)
            }
            HStack {
                if let w = writeBlocker(p) {
                    Label(w, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.orange)
                }
                Spacer()
                if ops.isEmpty {
                    if settled && p.first_sync == true {
                        Button("Mark as in sync") { Task { await model.applySync() } }
                            .secondaryAction()
                            .disabled(model.busy != nil || model.isLocked)
                    }
                    Button { } label: { Label("Sync", systemImage: "arrow.triangle.2.circlepath") }
                        .primaryAction()
                        .disabled(true)
                        .help("Nothing to write right now")
                } else {
                    Button { Task { await model.applySync() } } label: { Label(buttonTitle, systemImage: "arrow.triangle.2.circlepath") }
                        .primaryAction()
                        .disabled(model.busy != nil || writeBlocker(p) != nil)
                }
            }
        }
    }

    func emptyText(_ p: SidePlanResult, undecided: Bool, hasIssues: Bool, bothOff: Bool) -> String {
        if bothOff { return "Both Cues and Playlists are set to Off above. Pick a direction to compare and sync." }
        if undecided { return "Decide the differences above; what they lead to appears here." }
        if hasIssues { return "See Needs attention below for why these items could not be planned." }
        if p.scan.matched == 0 { return "No track is in both apps yet, so there is nothing to copy. Open Matching options below or check that both apps use the same music files." }
        let parts = [
            model.cueDirection != "off" ? "cues on \(p.scan.matched.formatted()) matched tracks match" : nil,
            model.playlistDirection != "off" && p.scan.playlists_paired > 0 ? "\(p.scan.playlists_paired.formatted()) paired playlists match" : nil,
        ].compactMap { $0 }
        return parts.isEmpty ? "Everything enabled is in sync." : "In sync: \(parts.joined(separator: ", and "))."
    }

    /// "Into djay Pro — 2,606 tracks to import · 146 playlists to reconnect · 18 playlist changes · 12 tracks with cue changes", expandable.
    func opsGroup(_ target: String, _ ops: [OpView]) -> some View {
        let imports = ops.filter { $0.kind == "import" }.count
        let links = ops.filter { $0.kind == "materialize" }.count
        let tracks = ops.filter(\.isTrack).count
        let cues = ops.filter(\.isCues).count
        let repairs = ops.filter(\.isRepair).count
        let otherLists = ops.count - tracks - cues - repairs
        let parts = [
            imports > 0 ? "\(imports.formatted()) \(imports == 1 ? "track" : "tracks") to import" : nil,
            links > 0 ? "\(links.formatted()) \(links == 1 ? "track" : "tracks") to link" : nil,
            repairs > 0 ? "\(repairs.formatted()) \(repairs == 1 ? "playlist" : "playlists") to reconnect" : nil,
            otherLists > 0 ? "\(otherLists.formatted()) playlist \(otherLists == 1 ? "change" : "changes")" : nil,
            cues > 0 ? "\(cues.formatted()) \(cues == 1 ? "track" : "tracks") with cue changes" : nil,
        ].compactMap { $0 }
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

    /// Actionable problems (e.g. djay browser index error, read-only playlist).
    func blockedCard(title: String, symbol: String, tint: Color, items: [PlanBlocked]) -> some View {
        let groups = Dictionary(grouping: items, by: \.reason).sorted { $0.value.count > $1.value.count }
        return Card(title: title, symbol: symbol, tint: tint) {
            ForEach(groups, id: \.key) { g in
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(Array(g.value.prefix(100).enumerated()), id: \.offset) { _, b in
                            Text("\(b.target == "djay" ? "djay Pro" : "rekordbox"): \(b.summary)").font(.caption)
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

    /// Permanent cross-app limits shown calmly as informational notes.
    func limitsCard(_ items: [PlanBlocked]) -> some View {
        let groups = Dictionary(grouping: items, by: \.reason).sorted { $0.value.count > $1.value.count }
        return Card(title: "Not supported by the other app (\(items.count.formatted()))", symbol: "info.circle") {
            ForEach(groups, id: \.key) { g in
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(Array(g.value.prefix(100).enumerated()), id: \.offset) { _, b in
                            Text(b.summary).font(.caption).foregroundStyle(.secondary)
                        }
                        if g.value.count > 100 { Text("and \((g.value.count - 100).formatted()) more").font(.caption).foregroundStyle(.secondary) }
                    }
                    .padding(.top, 2)
                } label: {
                    HStack(alignment: .firstTextBaseline) {
                        Text(g.key).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        Text(g.value.count.formatted()).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
            }
        }
    }

    func writeBlocker(_ p: SidePlanResult) -> String? {
        if model.isLocked { return "Turn off Performance Lock first." }
        let targets = Set(p.ops_view.map { $0.target == "djay" ? "djay" : "rekordbox" })
        let rb = targets.contains("rekordbox") && model.status.rekordbox_running == true
        let dj = targets.contains("djay") && model.status.djay_running == true
        if rb && dj { return "Quit rekordbox and djay Pro first." }
        if rb { return "Quit rekordbox first." }
        if dj { return "Quit djay Pro first." }
        return nil
    }

    struct FailureGroup: Identifiable {
        let reason: String
        let count: Int
        let example: String
        var id: String { reason }
    }

    /// The same failure for many changes is shown once, with a count.
    func failureGroups(_ failed: [[String]]) -> [FailureGroup] {
        var order: [String] = []
        var groups: [String: (Int, String)] = [:]
        for f in failed {
            let reason = f.count > 1 ? f[1...].joined(separator: ": ") : (f.first ?? "")
            let what = f.count > 1 ? f[0] : ""
            if let g = groups[reason] { groups[reason] = (g.0 + 1, g.1) } else { order.append(reason); groups[reason] = (1, what) }
        }
        return order.map { FailureGroup(reason: $0, count: groups[$0]!.0, example: groups[$0]!.1) }
    }

    func resultCard(_ r: SyncApplyReport) -> some View {
        let sides = r.sides_written.map { $0 == "djay" ? "djay Pro" : $0 }
        return Card(
            title: r.failed.isEmpty ? "Sync complete" : "Some changes were not written",
            symbol: r.failed.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill",
            tint: r.failed.isEmpty ? .green : .orange
        ) {
            Text("\(r.applied.count.formatted()) \(r.applied.count == 1 ? "change" : "changes") written to \(sides.isEmpty ? "nothing" : sides.joined(separator: " and ")).")
            ForEach(failureGroups(r.failed)) { g in
                VStack(alignment: .leading, spacing: 2) {
                    Text(g.reason).foregroundStyle(.red).font(.callout).textSelection(.enabled)
                    Text(g.count == 1 ? g.example : "\(g.count) changes, such as \(g.example)").font(.caption).foregroundStyle(.secondary)
                }
            }
            if !r.backups.isEmpty {
                Text("Backup saved: \(r.backups.joined(separator: ", "))").font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            HStack {
                Button("Compare again") { Task { await model.planSync() } }.secondaryAction().controlSize(.small)
                Button("Dismiss") { model.syncResult = nil }.secondaryAction().controlSize(.small)
            }
        }
    }
}

/// Directions for cues and playlists, and who wins where they differ before
/// the first sync.
struct SyncSettingsCard: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        Card(title: "What to sync", symbol: "slider.horizontal.3") {
            VStack(alignment: .leading, spacing: 14) {
                settingRow(
                    title: "Cues & loops",
                    detail: "Hot cues, memory cues and loops",
                    value: model.cueDirection,
                    choices: directionChoices
                ) { await model.setDirection(cues: $0) }

                settingRow(
                    title: "Playlists",
                    detail: "Playlists and track order",
                    value: model.playlistDirection,
                    choices: directionChoices
                ) { await model.setDirection(playlists: $0) }

                if model.cueDirection == "both" || model.playlistDirection == "both" {
                    Divider()
                    Text("When both apps already differ (first sync)")
                        .font(.subheadline.weight(.semibold))
                }
                if model.cueDirection == "both" {
                    settingRow(
                        title: "Cues",
                        detail: "A pad with a different cue in each app",
                        value: model.firstSyncCues,
                        choices: [
                            Choice(value: "ask", title: "Ask me"),
                            Choice(value: "rekordbox", title: "rekordbox"),
                            Choice(value: "djay", title: "djay Pro"),
                        ]
                    ) { await model.setFirstSync(cues: $0) }
                }
                if model.playlistDirection == "both" {
                    settingRow(
                        title: "Playlists",
                        detail: "Merge keeps every track from both apps",
                        value: model.firstSyncPlaylists,
                        choices: [
                            Choice(value: "merge", title: "Merge both"),
                            Choice(value: "ask", title: "Ask me"),
                            Choice(value: "rekordbox", title: "rekordbox"),
                            Choice(value: "djay", title: "djay Pro"),
                        ]
                    ) { await model.setFirstSync(playlists: $0) }
                }
                if model.cueDirection == "rekordbox_to_djay" || model.cueDirection == "djay_to_rekordbox"
                    || model.playlistDirection == "rekordbox_to_djay" || model.playlistDirection == "djay_to_rekordbox" {
                    Text("One-way: the source app always wins whenever the two differ — no conflicts to resolve.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    func settingRow(title: String, detail: String, value: String, choices: [Choice], set: @escaping (String) async -> Void) -> some View {
        HStack(alignment: .center, spacing: 16) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.body.weight(.medium))
                Text(detail).font(.caption).foregroundStyle(.secondary)
            }
            .frame(width: 165, alignment: .leading)
            Segmented(value: value, choices: choices, set: set)
                .fixedSize(horizontal: true, vertical: false)
            Spacer(minLength: 0)
        }
    }
}

struct ConflictsView: View {
    @EnvironmentObject var model: AppModel
    /// Choices not saved yet: conflict id -> "rekordbox" or "djay".
    @State private var choices: [String: String] = [:]
    @State private var search = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PageHeader(title: "Conflicts", subtitle: "Cues and playlists that differ between rekordbox and djay Pro. Pick which version to keep, then save; nothing is written until you sync.")
                if model.isLocked {
                    PerformanceLockBanner()
                }
                if let p = model.syncPlan {
                    let all = p.plan.conflicts
                    if all.isEmpty {
                        Card(title: "No conflicts", symbol: "checkmark.circle.fill", tint: .green) {
                            Text("Nothing needs a decision.").foregroundStyle(.secondary)
                            if !p.ops_view.isEmpty {
                                Button("Go to Sync (\(p.ops_view.count.formatted()) changes ready)") { model.pane = .sync }.secondaryAction()
                            }
                        }
                    } else {
                        if all.count > 10 {
                            TextField("Filter conflicts by track or playlist…", text: $search)
                                .textFieldStyle(.roundedBorder)
                                .frame(maxWidth: 340)
                        }
                        let shown = filtered(all)
                        let cues = shown.filter(\.isCues)
                        let lists = shown.filter { !$0.isCues }
                        if !cues.isEmpty { group("Cues & loops", "music.note", cues) }
                        if !lists.isEmpty { group("Playlists", "music.note.list", lists) }
                    }
                } else if !model.isLocked {
                    Card(title: "Not compared yet", symbol: "arrow.triangle.2.circlepath") {
                        Text("Compare both libraries to find what needs a decision. Nothing is written.").foregroundStyle(.secondary)
                        Button("Compare now") { Task { await model.planSync() } }
                            .primaryAction(large: false)
                            .disabled(model.busy != nil)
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
                    .disabled(model.busy != nil || model.isLocked)
                    .help("Read both libraries again and compare")
            }
        }
        .task {
            if model.syncPlan == nil && !model.isLocked {
                await model.planSync()
            }
        }
        .onChange(of: model.syncPlan?.plan.plan_id) { _ in
            let open = Set(model.syncPlan?.plan.conflicts.map(\.id) ?? [])
            choices = choices.filter { open.contains($0.key) }
        }
    }

    func filtered(_ items: [PlanConflict]) -> [PlanConflict] {
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return items }
        return items.filter {
            $0.title.lowercased().contains(q)
                || $0.description.lowercased().contains(q)
                || ($0.rekordbox_text?.lowercased().contains(q) ?? false)
                || ($0.djay_text?.lowercased().contains(q) ?? false)
        }
    }

    func group(_ title: String, _ symbol: String, _ items: [PlanConflict]) -> some View {
        let decided = items.filter { choices[$0.id] != nil }.count
        return Card(title: "\(title) (\(items.count.formatted()))", symbol: symbol) {
            HStack {
                Text("\(decided.formatted()) of \(items.count.formatted()) chosen").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("All rekordbox") { for c in items { choices[c.id] = "rekordbox" } }.secondaryAction().controlSize(.small)
                Button("All djay Pro") { for c in items { choices[c.id] = "djay" } }.secondaryAction().controlSize(.small)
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
            Text("\(choices.count.formatted()) \(choices.count == 1 ? "choice" : "choices") not saved yet")
            Spacer()
            Button("Discard") { choices = [:] }.secondaryAction()
            Button("Save and review changes") {
                let c = choices
                Task {
                    if await model.resolve(c) {
                        choices = [:]
                        model.pane = .sync
                    }
                }
            }
            .primaryAction(large: false)
            .disabled(model.busy != nil || model.isLocked)
        }
        .padding(12)
        .glassPanel(cornerRadius: 16)
        .padding(.horizontal, 24)
        .padding(.bottom, 12)
    }
}

/// One conflict: what it is, and each app's version as a spacious selectable tile.
struct ConflictRow: View {
    let conflict: PlanConflict
    @Binding var choice: String?

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(conflict.title).font(.body.weight(.medium)).lineLimit(2).help(conflict.title)
                if !conflict.isInitial {
                    Text(conflict.description).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            option("rekordbox", conflict.rekordbox_text, tint: .blue)
            option("djay", conflict.djay_text, tint: .purple)
        }
        .padding(.vertical, 8)
    }

    func option(_ side: String, _ text: String?, tint: Color) -> some View {
        let on = choice == side
        let appName = side == "djay" ? "djay Pro" : "rekordbox"
        return Button {
            choice = on ? nil : side
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text(appName).font(.caption2.weight(.semibold))
                    Spacer(minLength: 0)
                    if on {
                        Image(systemName: "checkmark.circle.fill").font(.caption)
                    }
                }
                Text(text ?? "—")
                    .font(.callout)
                    .monospacedDigit()
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .frame(width: 170, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(on ? tint.opacity(0.22) : Color.secondary.opacity(0.08))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(on ? tint : Color.secondary.opacity(0.22), lineWidth: on ? 1.5 : 0.75)
            )
        }
        .buttonStyle(.plain)
        .help(on ? "Keeping \(appName) (click again to undo)" : "Keep the \(appName) version")
    }
}
