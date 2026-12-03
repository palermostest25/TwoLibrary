import AppKit
import SwiftUI

enum Section: String, CaseIterable, Identifiable {
    case overview = "Overview", libraries = "Libraries", conflicts = "Conflicts", usb = "USB", backups = "Backups", settings = "Settings"
    var id: String { rawValue }
    var symbol: String {
        switch self {
        case .overview: return "gauge.with.dots.needle.33percent"
        case .libraries: return "music.note.list"
        case .conflicts: return "exclamationmark.triangle"
        case .usb: return "externaldrive"
        case .backups: return "clock.arrow.circlepath"
        case .settings: return "gearshape"
        }
    }
}

struct MainWindow: View {
    @EnvironmentObject var model: AppModel
    @State private var section: Section? = .overview

    var body: some View {
        NavigationSplitView {
            List(selection: $section) {
                ForEach(Section.allCases) { s in
                    NavigationLink(value: s) { Label(s.rawValue, systemImage: s.symbol) }
                }
            }
            .navigationSplitViewColumnWidth(min: 160, ideal: 180)
        } detail: {
            VStack(spacing: 0) {
                StatusHeader()
                Divider()
                Group {
                    switch section ?? .overview {
                    case .overview: OverviewView()
                    case .libraries: LibrariesView()
                    case .conflicts: ConflictsView()
                    case .usb: USBView()
                    case .backups: BackupsView()
                    case .settings: SettingsView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding()
            }
        }
        .frame(minWidth: 720, minHeight: 480)
        .alert("Something needs attention", isPresented: Binding(get: { model.lastError != nil }, set: { if !$0 { model.lastError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(model.lastError ?? "")
        }
    }
}

struct StatusHeader: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        HStack(spacing: 16) {
            Label(model.status.label, systemImage: model.status.symbol)
                .foregroundStyle(model.status.tint)
                .font(.headline)
                .accessibilityLabel("Sync state: \(model.status.label)")
            Text(model.status.message).foregroundStyle(.secondary).lineLimit(2)
            Spacer()
            AppPill(name: "rekordbox", running: model.status.rekordbox_running)
            AppPill(name: "djay Pro", running: model.status.djay_running)
            if let t = model.lastSuccess { Text("Last sync \(t)").font(.caption).foregroundStyle(.secondary) }
        }
        .padding(.horizontal)
        .padding(.vertical, 10)
    }
}

struct AppPill: View {
    let name: String
    let running: Bool?
    var body: some View {
        let text = running == nil ? "unknown" : (running! ? "open" : "closed")
        Text("\(name): \(text)")
            .font(.caption)
            .padding(.horizontal, 8).padding(.vertical, 3)
            .background(.quaternary, in: Capsule())
            .accessibilityLabel("\(name) is \(text)")
    }
}

struct OverviewView: View {
    @EnvironmentObject var model: AppModel
    @State private var showPreview = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Button { Task { await model.planSync(); showPreview = true } } label: { Label("Sync now…", systemImage: "arrow.triangle.2.circlepath") }
                    .keyboardShortcut("s", modifiers: [.command, .shift])
                Button { model.open("rekordbox") } label: { Label("Open rekordbox", systemImage: "arrow.right.circle") }
                    .keyboardShortcut("1", modifiers: [.command, .option])
                Button { model.open("djay") } label: { Label("Open djay Pro", systemImage: "arrow.right.circle") }
                    .keyboardShortcut("2", modifiers: [.command, .option])
            }
            .disabled(model.busy || model.config?.performance_lock == true)
            if model.busy { ProgressView().controlSize(.small) }
            GroupBox("What TwoLibrary does here") {
                VStack(alignment: .leading, spacing: 6) {
                    Text("• Reads both libraries without changing them and matches tracks by file.")
                    Text("• Testing build: experimental writes are on (Settings). Nothing is written until you press “Write changes”; every write needs the target app closed and makes a verified backup first.")
                    Text("• Never closes a running app. “Open …” waits for the other app to quit first.")
                    Text("• USB: converts a djay OneLibrary stick so older players can read it (experimental, see USB).")
                }
                .font(.callout)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .sheet(isPresented: $showPreview) { PlanPreview(isPresented: $showPreview) }
    }
}

struct PlanPreview: View {
    @EnvironmentObject var model: AppModel
    @Binding var isPresented: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Sync preview").font(.title2)
            if let p = model.plan {
                Text("\(p.ops.count) changes to write · \(p.conflicts.count) conflicts · \(p.blocked.count) not supported for these app builds")
                    .foregroundStyle(.secondary)
                List {
                    if !p.ops.isEmpty {
                        SwiftUI.Section("Will be written") { ForEach(p.ops) { o in Text("→ \(o.target): \(o.reason)") } }
                    }
                    if !p.conflicts.isEmpty {
                        SwiftUI.Section("Conflicts (nothing is written for these)") { ForEach(p.conflicts) { c in Text(c.description) } }
                    }
                    if !p.blocked.isEmpty {
                        SwiftUI.Section("Pending: not validated") { ForEach(p.blocked) { b in VStack(alignment: .leading) { Text(b.summary); Text(b.reason).font(.caption).foregroundStyle(.secondary) } } }
                    }
                    if !p.notes.isEmpty {
                        SwiftUI.Section("Notes") { ForEach(p.notes, id: \.self) { Text($0).font(.caption) } }
                    }
                }
                .frame(minHeight: 240)
            } else {
                ProgressView()
            }
            HStack {
                Spacer()
                Button("Cancel") { isPresented = false }.keyboardShortcut(.cancelAction)
                Button(model.plan?.ops.isEmpty == false ? "Write changes" : "Record reconciled state") {
                    Task { await model.applyPlan(); isPresented = false }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(model.plan == nil || model.busy)
            }
        }
        .padding()
        .frame(minWidth: 560, minHeight: 420)
    }
}

struct LibrariesView: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        Form {
            LabeledContent("rekordbox master.db") {
                HStack { Text(model.config?.rekordbox_db ?? "Not selected").foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle); Button("Choose…") { model.chooseLibrary("rekordbox_db") } }
            }
            LabeledContent("djay MediaLibrary.db") {
                HStack { Text(model.config?.djay_db ?? "Not selected").foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle); Button("Choose…") { model.chooseLibrary("djay_db") } }
            }
            HStack {
                Button("Run diagnostics") { Task { await model.runDoctor() } }
                Button("Export rekordbox.xml from rekordbox…") { model.exportXML(from: "rekordbox") }
                Button("…from djay") { model.exportXML(from: "djay") }
            }
            if !model.doctorText.isEmpty {
                ScrollView { Text(model.doctorText).font(.system(.caption, design: .monospaced)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(minHeight: 200)
            }
        }
        .formStyle(.grouped)
    }
}

struct ConflictsView: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        if model.conflicts.isEmpty {
            Text("No conflicts.").foregroundStyle(.secondary)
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
}

struct BackupsView: View {
    @EnvironmentObject var model: AppModel
    var body: some View {
        VStack(alignment: .leading) {
            Text("Every write is preceded by a verified, byte-exact backup. Restoring needs the app closed and explicit confirmation (twolibrary recover --restore).")
                .font(.callout).foregroundStyle(.secondary)
            List(model.journal) { e in
                HStack { Text(e.kind).font(.body.monospaced()); Spacer(); Text(e.at).foregroundStyle(.secondary) }
            }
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
                Toggle("Sync automatically when an app quits (validated changes only)", isOn: Binding(get: { c.auto_sync }, set: { v in Task { await model.setConfig(["auto_sync": v]) } }))
                Picker("Direction", selection: Binding(get: { c.direction }, set: { v in Task { await model.setConfig(["direction": v]) } })) {
                    Text("Both ways").tag("both")
                    Text("rekordbox → djay").tag("rekordbox_to_djay")
                    Text("djay → rekordbox").tag("djay_to_rekordbox")
                }
                Toggle("Create playlists that exist in one app only", isOn: Binding(get: { c.create_missing_playlists }, set: { v in Task { await model.setConfig(["create_missing_playlists": v]) } }))
                Toggle("Performance Lock (no writes, no USB changes, no scans)", isOn: Binding(get: { c.performance_lock }, set: { v in Task { await model.setConfig(["performance_lock": v]) } }))
                Toggle("Testing mode: experimental writes to rekordbox and djay (backed up first)", isOn: Binding(get: { c.experimental_writes }, set: { v in Task { await model.setConfig(["experimental_writes": v]) } }))
                Toggle("Allow writes after a verified backup (unofficial; see documentation)", isOn: Binding(get: { c.writes_consented }, set: { v in Task { await model.setConfig(["writes_consented": v]) } }))
                Toggle("Start TwoLibrary at login", isOn: Binding(get: { c.start_at_login }, set: { v in Task { await model.setConfig(["start_at_login": v]) } }))
            }
            SwiftUI.Section("Database passphrases (stored in your keychain)") {
                SecureField("rekordbox master.db passphrase", text: $rbKey)
                SecureField("OneLibrary (USB) passphrase", text: $olKey)
                HStack {
                    Button("Save") {
                        if !rbKey.isEmpty { Keychain.set("rekordbox", rbKey) }
                        if !olKey.isEmpty { Keychain.set("onelibrary", olKey) }
                        rbKey = ""; olKey = ""
                    }
                    Button("Forget saved passphrases", role: .destructive) { Keychain.remove("rekordbox"); Keychain.remove("onelibrary") }
                }
                Text("TwoLibrary does not include these vendor passphrases.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

struct MenuBarContent: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("\(model.status.label) — \(model.status.message)")
        if let t = model.lastSuccess { Text("Last sync: \(t)") }
        Divider()
        Button("Open rekordbox") { model.open("rekordbox") }.disabled(model.config?.performance_lock == true)
        Button("Open djay Pro") { model.open("djay") }.disabled(model.config?.performance_lock == true)
        Button("USB export…") { openWindow(id: "usb") }
        Divider()
        Toggle("Pause automatic sync", isOn: Binding(get: { !(model.config?.auto_sync ?? false) }, set: { v in Task { await model.setConfig(["auto_sync": !v]) } }))
        Toggle("Performance Lock", isOn: Binding(get: { model.config?.performance_lock ?? false }, set: { _ in Task { await model.togglePerformanceLock() } }))
        Divider()
        Button("Open TwoLibrary…") { openWindow(id: "main"); NSApp.activate(ignoringOtherApps: true) }
        Button("Quit TwoLibrary") { model.stopAgent(); NSApp.terminate(nil) }.keyboardShortcut("q")
    }
}
