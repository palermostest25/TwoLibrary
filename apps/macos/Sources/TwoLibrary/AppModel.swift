import AppKit
import CTwoLibrary
import Foundation
import ServiceManagement

/// Everything the windows and the menu bar show. Bridge calls run on a
/// background queue; results are published on the main actor.
@MainActor
final class AppModel: ObservableObject {
    // Navigation
    @Published var pane: Pane? = {
        // TWOLIBRARY_START_PANE=usb opens a specific page (used by the CI UI test).
        if let want = ProcessInfo.processInfo.environment["TWOLIBRARY_START_PANE"]?.lowercased() {
            return Pane.allCases.first { $0.rawValue.lowercased().hasPrefix(want) } ?? .home
        }
        return .home
    }()

    // Status and settings
    @Published var status = AgentStatus.starting
    @Published var config: Config?
    @Published var errorMessage: String?
    @Published private(set) var busy: String?
    private var busyStack: [String] = []

    // USB
    @Published var volumes: [UsbVolume] = []
    @Published var selectedVolume: String?
    @Published var usbPlan: UsbPlan?
    @Published var usbPlanError: String?
    @Published var usbResult: UsbApplyReport?
    @Published var usbVerify: UsbVerify?
    @Published var existingPolicy = "ask"
    @Published var includeWithoutAnalysis = false

    // Libraries and sync
    @Published var libraries: [String: LibraryData] = [:]
    @Published var libraryErrors: [String: String] = [:]
    @Published var syncPlan: SidePlanResult?
    @Published var syncResult: SyncApplyReport?
    @Published var backups: [BackupEntry] = []
    @Published var diagnosticsCopied = false
    @Published var switchingTo: String?

    private var agent: UnsafeMutableRawPointer?
    private var observers: [NSObjectProtocol] = []
    private var lastConfigChange = Date.distantPast

    init() {
        startAgent()
        let nc = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification, NSWorkspace.didRenameVolumeNotification] {
            observers.append(nc.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in await self?.refreshVolumes() }
            })
        }
        Task {
            await refreshConfig()
            await refreshVolumes()
            await refreshStatus()
        }
    }

    var isLocked: Bool { config?.performance_lock == true || status.state == "locked" }

    // MARK: plumbing

    private func pushBusy(_ label: String) {
        busyStack.append(label)
        busy = label
    }

    private func popBusy(_ label: String) {
        if let idx = busyStack.lastIndex(of: label) {
            busyStack.remove(at: idx)
        }
        busy = busyStack.last
    }

    private func run<T>(_ label: String, _ work: @escaping () throws -> T) async -> T? {
        pushBusy(label)
        defer { popBusy(label) }
        do {
            return try await Bridge.run(work)
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    func startAgent() {
        stopAgent()
        let ctx = Unmanaged.passUnretained(self).toOpaque()
        var reqObj: [String: Any] = ["cmd": "agent", "args": ["poll_secs": 1]]
        var keys: [String: String] = [:]
        if let k = Keychain.get("rekordbox") { keys["rekordbox"] = k }
        if let k = Keychain.get("onelibrary") { keys["onelibrary"] = k }
        reqObj["keys"] = keys
        let req: String
        if let data = try? JSONSerialization.data(withJSONObject: reqObj),
           let text = String(data: data, encoding: .utf8) {
            req = text
        } else {
            req = #"{"cmd":"agent","args":{"poll_secs":1}}"#
        }
        agent = req.withCString { tl_agent_start($0, { json, ctx in
            guard let json, let ctx else { return }
            let data = Data(String(cString: json).utf8)
            guard let st = try? JSONDecoder().decode(AgentStatus.self, from: data) else { return }
            let model = Unmanaged<AppModel>.fromOpaque(ctx).takeUnretainedValue()
            Task { @MainActor in
                if model.config?.performance_lock == true && st.state != "locked"
                    && Date().timeIntervalSince(model.lastConfigChange) < 2.0 {
                    return
                }
                model.status = st
            }
        }, ctx) }
    }

    func stopAgent() {
        if let a = agent { tl_agent_stop(a) }
        agent = nil
    }

    /// Restart the background agent after custom passphrases change in Keychain.
    func restartAgent() {
        let oldAddr = agent.map { UInt(bitPattern: $0) }
        agent = nil
        Task {
            if let oldAddr {
                _ = try? await Bridge.run {
                    if let ptr = UnsafeMutableRawPointer(bitPattern: oldAddr) {
                        tl_agent_stop(ptr)
                    }
                }
            }
            startAgent()
            await refreshStatus()
        }
    }

    // MARK: status and settings

    func refreshStatus() async {
        if let s = await run("Checking libraries…", { try Bridge.decode(AgentStatus.self, "status") }) { status = s }
    }

    func refreshConfig() async {
        if let c = await run("Loading settings…", { try Bridge.decode(Config.self, "config_get") }) { config = c }
    }

    func setConfig(_ patch: [String: Any], refreshStatus refresh: Bool = true) async {
        let wasLocked = config?.performance_lock == true
        if let c = await run("Saving…", { try Bridge.decode(Config.self, "config_set", patch) }) {
            config = c
            lastConfigChange = Date()
            if c.performance_lock {
                var s = status
                s.state = "locked"
                s.message = "Performance Lock is on — pausing scans and writes"
                status = s
                return
            }
        }
        if let login = patch["start_at_login"] as? Bool { LoginItem.set(login) }
        let unlocked = wasLocked && config?.performance_lock == false
        if unlocked && (pane == .sync || pane == .conflicts || syncPlan != nil) {
            await planSync()
        } else if refresh {
            await refreshStatus()
        }
    }

    func setPerformanceLock(_ on: Bool) async {
        await setConfig(["performance_lock": on])
    }

    func chooseLibrary(_ key: String) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.treatsFilePackagesAsDirectories = true
        panel.showsHiddenFiles = true
        panel.message = key == "rekordbox_db" ? "Choose rekordbox’s master.db (usually ~/Library/Pioneer/rekordbox)" : "Choose djay’s MediaLibrary.db (inside ~/Music/djay)"
        if panel.runModal() == .OK, let url = panel.url {
            Task {
                await setConfig([key: url.path])
                libraries = [:]
                syncPlan = nil
                syncResult = nil
            }
        }
    }

    // MARK: USB

    func refreshVolumes() async {
        guard let v = await run("Looking for USB sticks…", { try Bridge.decode([UsbVolume].self, "usb_volumes") }) else { return }
        volumes = v
        if let sel = selectedVolume, !v.contains(where: { $0.path == sel }) {
            selectedVolume = nil
            usbPlan = nil
        }
        if selectedVolume == nil, let first = v.first(where: { $0.has_onelibrary }) {
            await select(volume: first.path)
        }
    }

    func select(volume path: String) async {
        selectedVolume = path
        usbPlan = nil
        usbResult = nil
        usbVerify = nil
        usbPlanError = nil
        await dryRun()
    }

    private var usbOptions: [String: Any] {
        ["convert": ["include_without_analysis": includeWithoutAnalysis], "existing": existingPolicy, "profile": "xdj-rr"]
    }

    /// Reads the stick and works out exactly what a conversion would do.
    func dryRun() async {
        guard let path = selectedVolume, let vol = volumes.first(where: { $0.path == path }), vol.has_onelibrary || vol.has_legacy else { return }
        let opts = usbOptions
        pushBusy("Reading the stick…")
        defer { popBusy("Reading the stick…") }
        do {
            usbPlan = try await Bridge.run { try Bridge.decode(UsbPlan.self, "usb_plan", ["volume": path, "options": opts]) }
            usbPlanError = nil
        } catch {
            usbPlan = nil
            usbPlanError = error.localizedDescription
        }
    }

    func convert() async {
        guard let p = usbPlan, p.action == "write" else { return }
        let id = p.plan_id
        if let r = await run("Converting and verifying…", { try Bridge.decode(UsbApplyReport.self, "usb_apply", ["plan_id": id]) }) {
            usbResult = r
            await refreshVolumes()
            await dryRun()
        }
    }

    func verify() async {
        guard let path = selectedVolume else { return }
        usbVerify = await run("Verifying…", { try Bridge.decode(UsbVerify.self, "usb_verify", ["volume": path]) })
    }

    func recover() async {
        guard let path = selectedVolume else { return }
        _ = await run("Recovering…", { try Bridge.call("usb_recover", ["volume": path]) })
        await refreshVolumes()
        await dryRun()
    }

    func eject() async {
        guard let path = selectedVolume else { return }
        if await run("Ejecting…", { try Bridge.call("usb_eject", ["volume": path]) }) != nil {
            selectedVolume = nil
            usbPlan = nil
            await refreshVolumes()
        }
    }

    // MARK: libraries

    func loadLibrary(_ side: String, force: Bool = false) async {
        if libraries[side] != nil && !force { return }
        let label = "Reading \(side == "djay" ? "djay Pro" : "rekordbox")…"
        pushBusy(label)
        defer { popBusy(label) }
        do {
            libraries[side] = try await Bridge.run { try Bridge.decode(LibraryData.self, "library_browse", ["side": side]) }
            libraryErrors[side] = nil
        } catch {
            libraryErrors[side] = error.localizedDescription
        }
    }

    func exportXML(from side: String) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "rekordbox.xml"
        panel.message = "A rekordbox XML file you can import in rekordbox (File › Import › rekordbox xml)."
        if panel.runModal() == .OK, let url = panel.url {
            Task { _ = await run("Exporting…", { try Bridge.call("xml_export", ["from": side, "out": url.path]) }) }
        }
    }

    // MARK: sync

    func planSync(keepResult: Bool = false) async {
        if config?.performance_lock == true {
            var s = status
            s.state = "locked"
            s.message = "Performance Lock is on — pausing scans and writes"
            status = s
            return
        }
        if !keepResult { syncResult = nil }
        syncPlan = await run("Comparing rekordbox and djay…", { try Bridge.decode(SidePlanResult.self, "sync_plan") })
        if let p = syncPlan { reflect(p) }
    }

    /// Conflicts still waiting for a decision, from the latest comparison
    /// (or the background agent's, before the Sync page has compared).
    var conflictCount: Int { syncPlan?.plan.conflicts.count ?? status.conflicts ?? 0 }

    // Sync settings. Each is saved, then both libraries are compared again
    // (the comparison also updates the status shown on Home).

    var cueDirection: String { config?.direction ?? "both" }
    var playlistDirection: String { config?.playlist_direction ?? cueDirection }

    func setDirection(cues d: String) async {
        // Playlists keep their own direction when cues change.
        var patch: [String: Any] = ["direction": d]
        if config?.playlist_direction == nil { patch["playlist_direction"] = playlistDirection }
        await setConfig(patch, refreshStatus: false)
        await planSync()
    }

    func setDirection(playlists d: String) async {
        await setConfig(["playlist_direction": d], refreshStatus: false)
        await planSync()
    }

    /// Where cues differ and were never synced: "ask", "rekordbox" or "djay".
    var firstSyncCues: String { config?.initial_cues ?? "ask" }
    /// Where playlists differ and were never synced: "ask", "rekordbox", "djay" or "merge".
    var firstSyncPlaylists: String {
        if let s = config?.initial_playlists { return s }
        return config?.merge_playlists == true ? "merge" : "ask"
    }

    func setFirstSync(cues choice: String) async {
        await setConfig(["initial_cues": choice == "ask" ? NSNull() : choice], refreshStatus: false)
        await planSync()
    }

    func setFirstSync(playlists choice: String) async {
        let side: Any = (choice == "rekordbox" || choice == "djay") ? choice : NSNull()
        await setConfig(["initial_playlists": side, "merge_playlists": choice == "merge"], refreshStatus: false)
        await planSync()
    }

    /// Keep the status shown on Home in step with the comparison just made,
    /// so Home and the Sync and Conflicts pages never disagree.
    private func reflect(_ p: SidePlanResult) {
        var s = status
        if let rb = p.rekordbox_running { s.rekordbox_running = rb }
        if let dj = p.djay_running { s.djay_running = dj }
        if p.performance_lock == true || config?.performance_lock == true {
            s.state = "locked"
            s.message = "Performance Lock is on — pausing scans and writes"
            status = s
            return
        }
        let ops = p.ops_view
        let repairs = ops.filter(\.isRepair).count
        let actionableBlocked = p.plan.blocked.filter { !$0.isPermanentLimit }
        s.conflicts = p.plan.conflicts.count
        s.pending_changes = ops.count
        s.last_plan = p.plan.plan_id
        if !p.plan.conflicts.isEmpty {
            s.state = "conflict"
            let n = p.plan.conflicts.count
            s.message = "\(n) \(n == 1 ? "conflict needs" : "conflicts need") your decision"
        } else if !ops.isEmpty {
            s.state = "pending"
            let needsRb = ops.contains { $0.target == "rekordbox" } && s.rekordbox_running == true
            let needsDj = ops.contains { $0.target == "djay" } && s.djay_running == true
            if repairs == ops.count {
                let word = repairs == 1 ? "playlist" : "playlists"
                s.message = needsDj
                    ? "\(repairs) \(word) ready to reconnect in djay Pro — quit djay Pro first"
                    : "\(repairs) \(word) ready to reconnect in djay Pro"
            } else if needsRb && needsDj {
                s.message = "\(ops.count) changes ready — quit rekordbox and djay Pro to sync"
            } else if needsDj {
                s.message = "\(ops.count) changes ready — quit djay Pro to sync"
            } else if needsRb {
                s.message = "\(ops.count) changes ready — quit rekordbox to sync"
            } else {
                s.message = "\(ops.count) \(ops.count == 1 ? "change" : "changes") ready to sync"
            }
        } else if let prob = p.scan.djay.index_problem {
            s.state = "blocked"
            s.message = prob
        } else if !actionableBlocked.isEmpty {
            s.state = "blocked"
            let n = actionableBlocked.count
            s.message = "\(n) \(n == 1 ? "item" : "items") could not be planned — open Sync for details"
        } else {
            s.state = "ready"
            s.message = "Libraries are in sync"
        }
        status = s
    }

    func setMatchByMetadata(_ on: Bool) async {
        await setConfig(["match_by_metadata": on], refreshStatus: false)
        await planSync()
    }

    /// Confirm suggested pairs (same title, artist and length).
    func pair(_ rows: [SuggestionRow]) async {
        let pairs = rows.map { ["rekordbox": $0.rekordbox, "djay": $0.djay] }
        if await run("Pairing tracks…", { try Bridge.call("pair_tracks", ["pairs": pairs]) }) != nil {
            libraries = [:]
            await planSync()
        }
    }

    /// Copy a structure report of both libraries to the clipboard.
    func copyDiagnostics() async {
        struct D: Decodable { var text: String }
        if let d = await run("Collecting diagnostics…", { try Bridge.decode(D.self, "diagnostics") }) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(d.text, forType: .string)
            diagnosticsCopied = true
        }
    }

    func resetDecisions() async {
        if await run("Resetting saved decisions…", { try Bridge.call("reset_decisions") }) != nil {
            await planSync()
        }
    }

    func applySync() async {
        guard let p = syncPlan else { return }
        let id = p.plan.plan_id
        let label = "Writing changes (with backup)…"
        pushBusy(label)
        defer { popBusy(label) }
        do {
            let r = try await Bridge.run { try Bridge.decode(SyncApplyReport.self, "sync_apply", ["plan_id": id]) }
            syncResult = r
            libraries = [:]
            // Re-compare once (also refreshes status & Open/Closed badges without double-scanning).
            await planSync(keepResult: true)
            await refreshBackups()
        } catch {
            let msg = error.localizedDescription
            errorMessage = msg
            // If the libraries changed while the user was reviewing, refresh the preview automatically.
            if msg.contains("changed after this preview") || msg.contains("Quit ") {
                await planSync()
            }
        }
    }

    /// Keep one app's version of a cue or playlist changed in both apps.
    /// Nothing is written until the next sync.
    @discardableResult
    func resolve(_ id: String, keep: String) async -> Bool {
        await resolve([id: keep])
    }

    /// Apply many choices at once (conflict id -> "rekordbox" or "djay"),
    /// then compare again so the chosen versions show up as changes.
    @discardableResult
    func resolve(_ choices: [String: String]) async -> Bool {
        guard !choices.isEmpty else { return true }
        let list = choices.map { ["conflict_id": $0.key, "keep": $0.value] }
        if await run("Saving \(choices.count) decisions…", { try Bridge.call("resolve_conflicts", ["choices": list]) }) != nil {
            await planSync()
            return true
        }
        return false
    }

    func switchTo(_ side: String) {
        switchingTo = side
        Task {
            defer { switchingTo = nil }
            let target = side == "djay" ? "djay Pro" : "rekordbox"
            _ = await run("Switching to \(target)…", { try Bridge.call("switch", ["to": side, "timeout_secs": 900, "launch": true]) })
            await refreshStatus()
            if pane == .sync || syncPlan != nil {
                await planSync()
            }
        }
    }

    // MARK: backups

    func refreshBackups() async {
        if let b = await run("Loading backups…", { try Bridge.decode([BackupEntry].self, "backups") }) { backups = b }
    }

    func restore(_ b: BackupEntry) async {
        let side = b.side
        let dir = b.dir
        if await run("Restoring backup…", { try Bridge.call("backup_restore", ["side": side, "dir": dir]) }) != nil {
            libraries = [:]
            syncPlan = nil
            await refreshBackups()
            await refreshStatus()
        }
    }
}

/// Opt-in login item (synchronous ServiceManagement API).
enum LoginItem {
    static func set(_ enabled: Bool) {
        do {
            if enabled { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
        } catch {
            NSLog("TwoLibrary: login item change failed: \(error.localizedDescription)")
        }
    }
}
