import AppKit
import CTwoLibrary
import Foundation
import ServiceManagement

/// Observable state shared by the menu bar and the main window. All bridge
/// calls run off the main thread.
@MainActor
final class AppModel: ObservableObject {
    @Published var status = AgentStatus.unknown
    @Published var config: Config?
    @Published var plan: SyncPlan?
    @Published var conflicts: [StoredConflict] = []
    @Published var journal: [JournalEntry] = []
    @Published var doctorText = ""
    @Published var busy = false
    @Published var lastError: String?
    @Published var lastSuccess: String?

    private var agent: UnsafeMutableRawPointer?

    init() {
        Task { await refreshAll() }
        startAgent()
    }

    func startAgent() {
        let ctx = Unmanaged.passUnretained(self).toOpaque()
        let req = #"{"cmd":"agent","args":{"poll_secs":3}}"#
        agent = req.withCString { tl_agent_start($0, { json, ctx in
            guard let json, let ctx else { return }
            let data = Data(String(cString: json).utf8)
            guard let st = try? JSONDecoder().decode(AgentStatus.self, from: data) else { return }
            let model = Unmanaged<AppModel>.fromOpaque(ctx).takeUnretainedValue()
            Task { @MainActor in model.status = st }
        }, ctx) }
    }

    func stopAgent() {
        if let a = agent { tl_agent_stop(a) }
        agent = nil
    }

    private func perform(_ label: String, _ work: @escaping () throws -> Void) async {
        busy = true
        defer { busy = false }
        do {
            try await Bridge.run(work)
            lastError = nil
        } catch {
            lastError = "\(label): \(error.localizedDescription)"
        }
    }

    func refreshAll() async {
        await perform("Status") {
            let st = try Bridge.decode(AgentStatus.self, "status")
            let cfg = try Bridge.decode(Config.self, "config_get")
            let c = try Bridge.decode([StoredConflict].self, "conflicts")
            let j = try Bridge.decode([JournalEntry].self, "journal", ["limit": 50])
            Task { @MainActor in
                self.status = st
                self.config = cfg
                self.conflicts = c
                self.journal = j
            }
        }
    }

    func runDoctor() async {
        await perform("Doctor") {
            let any = try Bridge.call("doctor")
            let data = try JSONSerialization.data(withJSONObject: any, options: [.prettyPrinted, .sortedKeys])
            let text = String(decoding: data, as: UTF8.self)
            Task { @MainActor in self.doctorText = text }
        }
    }

    /// Plan only; the user reviews the preview before anything is written.
    func planSync(initialSource: String? = nil) async {
        await perform("Plan") {
            var args: [String: Any] = [:]
            if let s = initialSource {
                args["initial_cues"] = s
                args["initial_playlists"] = s
            }
            let r = try Bridge.decode(SidePlanResult.self, "sync_plan", args)
            Task { @MainActor in self.plan = r.plan }
        }
    }

    func applyPlan() async {
        guard let p = plan else { return }
        await perform("Sync") {
            _ = try Bridge.call("sync_apply", ["plan_id": p.plan_id])
            Task { @MainActor in
                self.plan = nil
                self.lastSuccess = Date().formatted(date: .omitted, time: .shortened)
            }
        }
        await refreshAll()
    }

    func resolve(_ id: String, keep: String) async {
        await perform("Resolve") { _ = try Bridge.call("resolve_conflict", ["conflict_id": id, "keep": keep]) }
        await refreshAll()
    }

    /// Controlled switch: waits for the other app to quit, syncs what is
    /// validated, then opens the target. Never force-quits anything.
    func switchTo(_ side: String) async {
        await perform("Switch") { _ = try Bridge.call("switch", ["to": side, "timeout_secs": 900, "launch": true]) }
        await refreshAll()
    }

    func open(_ side: String) {
        Task { await switchTo(side) }
    }

    func setConfig(_ patch: [String: Any]) async {
        await perform("Settings") {
            let cfg = try Bridge.decode(Config.self, "config_set", patch)
            Task { @MainActor in self.config = cfg }
        }
        if let login = patch["start_at_login"] as? Bool {
            // Opt-in only; never enabled by default.
            LoginItem.set(login)
        }
        await refreshAll()
    }

    func togglePerformanceLock() async {
        await setConfig(["performance_lock": !(config?.performance_lock ?? false)])
    }

    func chooseLibrary(_ key: String) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.treatsFilePackagesAsDirectories = true
        panel.message = key == "rekordbox_db" ? "Choose rekordbox master.db" : "Choose djay MediaLibrary.db"
        if panel.runModal() == .OK, let url = panel.url {
            Task { await setConfig([key: url.path]) }
        }
    }

    func exportXML(from side: String) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "rekordbox.xml"
        panel.message = "Derived interchange file. TwoLibrary never imports it into rekordbox."
        if panel.runModal() == .OK, let url = panel.url {
            Task { await perform("XML export") { _ = try Bridge.call("xml_export", ["from": side, "out": url.path]) } }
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
