import AppKit
import Foundation

/// USB window state: one stick at a time, dry run before convert.
@MainActor
final class USBModel: ObservableObject {
    @Published var volume: URL?
    @Published var inspection: [String: Any] = [:]
    @Published var plan: UsbPlanSummary?
    @Published var existingPolicy = "ask"
    @Published var includeWithoutAnalysis = false
    @Published var message: String?
    @Published var busy = false

    func chooseVolume() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.directoryURL = URL(fileURLWithPath: "/Volumes")
        panel.message = "Choose the USB stick (the folder that contains PIONEER)"
        if panel.runModal() == .OK, let url = panel.url {
            volume = url
            plan = nil
            Task { await inspect() }
        }
    }

    private func run(_ work: @escaping () throws -> Void) async {
        busy = true
        defer { busy = false }
        do { try await Bridge.run(work) } catch { message = error.localizedDescription }
    }

    func inspect() async {
        guard let v = volume else { return }
        await run {
            let r = try Bridge.call("usb_inspect", ["volume": v.path]) as? [String: Any] ?? [:]
            Task { @MainActor in self.inspection = r }
        }
    }

    func dryRun() async {
        guard let v = volume else { return }
        message = nil
        let opts: [String: Any] = [
            "convert": ["include_without_analysis": includeWithoutAnalysis],
            "existing": existingPolicy,
            "profile": "xdj-rr",
        ]
        await run {
            let p = try Bridge.decode(UsbPlanSummary.self, "usb_plan", ["volume": v.path, "options": opts])
            Task { @MainActor in self.plan = p }
        }
    }

    func convert() async {
        guard let p = plan, p.action == "write" else { return }
        await run {
            _ = try Bridge.call("usb_apply", ["plan_id": p.plan_id])
            Task { @MainActor in
                self.message = "Converted and verified. Test the stick on the player before relying on it."
                self.plan = nil
            }
        }
        await inspect()
    }

    func verify() async {
        guard let v = volume else { return }
        await run {
            let r = try Bridge.call("usb_verify", ["volume": v.path]) as? [String: Any] ?? [:]
            let ok = r["ok"] as? Bool ?? false
            Task { @MainActor in self.message = ok ? "Verification passed (independent parser)." : "Verification found problems; see details." }
        }
    }

    func eject() async {
        guard let v = volume else { return }
        await run { _ = try Bridge.call("usb_eject", ["volume": v.path]) }
        message = "Ejected."
        volume = nil
    }
}
