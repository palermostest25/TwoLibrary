import SwiftUI

/// Convert a djay OneLibrary stick so older players (XDJ-RR, CDJ-2000NXS2, ...)
/// can read it too. Sticks appear automatically when plugged in.
struct USBConverterView: View {
    @EnvironmentObject var model: AppModel
    @State private var confirm = false

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text("USB sticks").font(.headline)
                    Spacer()
                    Button { Task { await model.refreshVolumes() } } label: { Image(systemName: "arrow.clockwise") }
                        .buttonStyle(.borderless)
                        .help("Look for sticks again")
                }
                .padding(12)
                List(selection: Binding(get: { model.selectedVolume }, set: { v in if let v { Task { await model.select(volume: v) } } })) {
                    ForEach(model.volumes) { v in
                        VStack(alignment: .leading, spacing: 2) {
                            Label(v.name, systemImage: v.converted ? "checkmark.seal.fill" : "externaldrive.fill")
                            Text(v.stateText).font(.caption).foregroundStyle(.secondary)
                            Text("\(v.filesystem ?? "?") · \(bytes(v.available_bytes)) free").font(.caption2).foregroundStyle(.tertiary)
                        }
                        .tag(v.path)
                        .padding(.vertical, 3)
                    }
                }
                if model.volumes.isEmpty {
                    Text("Plug in a USB stick exported from djay Pro.").font(.callout).foregroundStyle(.secondary).padding(12)
                }
            }
            .frame(minWidth: 220, idealWidth: 250, maxWidth: 320)

            detail.frame(minWidth: 520, maxWidth: .infinity, maxHeight: .infinity)
        }
        .confirmationDialog("Convert this stick for older players?", isPresented: $confirm) {
            Button("Convert") { Task { await model.convert() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("TwoLibrary adds a Device Library (export.pdb) next to the OneLibrary database. Your music, analysis files and the OneLibrary database are not changed, and anything it replaces is backed up on the stick first.")
        }
    }

    @ViewBuilder var detail: some View {
        if let path = model.selectedVolume, let v = model.volumes.first(where: { $0.path == path }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    header(v)
                    if v.pending_recovery {
                        Card(title: "A previous conversion was interrupted", symbol: "bandage") {
                            Text("The stick was removed or the computer stopped while writing. TwoLibrary can finish or undo it safely.")
                            Button("Recover") { Task { await model.recover() } }
                        }
                    }
                    if !v.isFAT32 {
                        Label("This stick is \(v.filesystem ?? "not FAT32"). Older players like the XDJ-RR need FAT32. TwoLibrary never formats disks — use Disk Utility (MS-DOS (FAT), Master Boot Record) on an empty stick if needed.", systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.orange).font(.callout)
                    }
                    if let r = model.usbResult { resultCard(r) }
                    if let e = model.usbPlanError {
                        Card(title: "Can’t read this stick", symbol: "xmark.octagon") { Text(e).textSelection(.enabled) }
                    }
                    if let p = model.usbPlan { planView(p) }
                    if let vr = model.usbVerify { verifyCard(vr) }
                }
                .padding(20)
            }
        } else {
            VStack(spacing: 12) {
                Image(systemName: "externaldrive.badge.plus").font(.system(size: 48)).foregroundStyle(.secondary)
                Text("Choose a USB stick").font(.title3)
                Text("Export a playlist to USB in djay Pro, plug the stick in, and select it here.").foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    func header(_ v: UsbVolume) -> some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 4) {
                Text(v.name).font(.largeTitle.weight(.semibold))
                Text("\(v.filesystem ?? "?") · \(bytes(v.total_bytes)) · \(bytes(v.available_bytes)) free").foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Pill(text: "OneLibrary", on: v.has_onelibrary)
                    Pill(text: "Device Library", on: v.has_legacy)
                    Pill(text: "Preset: XDJ-RR", on: true)
                }
            }
            Spacer()
            HStack {
                Button("Verify") { Task { await model.verify() } }.secondaryAction().disabled(!v.has_legacy)
                Button("Eject") { Task { await model.eject() } }.secondaryAction()
                Button { confirm = true } label: { Text(model.usbPlan?.action == "up_to_date" ? "Up to date" : "Convert for XDJ-RR") .frame(minWidth: 80) }
                    .primaryAction()
                    .disabled(model.usbPlan?.action != "write" || model.busy != nil)
                    .keyboardShortcut(.defaultAction)
            }
        }
    }

    @ViewBuilder func planView(_ p: UsbPlan) -> some View {
        Card(title: summaryTitle(p), symbol: "list.bullet.rectangle") {
            HStack(spacing: 24) {
                Stat(value: "\(p.tracks.count)", label: "tracks")
                Stat(value: "\(p.playlists.filter { !$0.is_folder }.count)", label: "playlists")
                Stat(value: "\(p.skipped.count)", label: "skipped")
                Stat(value: bytes(p.bytes_to_write), label: "to write")
                Stat(value: bytes(p.bytes_to_copy), label: "audio copied")
            }
            if p.history_plays_carried > 0 {
                Text("\(p.history_plays_carried) plays recorded by players are kept.").font(.caption).foregroundStyle(.secondary)
            }
        }
        if p.action == "needs_decision" || p.existing.kind == "foreign" || p.existing.kind == "ours_modified" {
            Card(title: "This stick already has a Device Library", symbol: "questionmark.folder") {
                Text(p.existing.kind == "ours_modified"
                     ? "It changed since TwoLibrary wrote it (a player may have added history, or rekordbox exported to it)."
                     : "It has \(p.existing.playlists.map(String.init) ?? "?") playlists and \(p.existing.tracks.map(String.init) ?? "?") tracks written by something else.")
                Picker("What should happen to it?", selection: $model.existingPolicy) {
                    Text("Choose…").tag("ask")
                    Text("Keep it, don’t convert").tag("keep")
                    Text("Replace it (backup kept)").tag("replace")
                    Text("Merge: keep its extra playlists (backup kept)").tag("merge")
                }
                .onChange(of: model.existingPolicy) { _ in Task { await model.dryRun() } }
            }
        }
        if !p.skipped.isEmpty {
            Card(title: "Not included (\(p.skipped.count))", symbol: "minus.circle") {
                ForEach(p.skipped) { s in
                    VStack(alignment: .leading) {
                        Text(s.title).bold()
                        Text(s.reason).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Toggle("Include tracks without analysis (no waveform or cues on old players)", isOn: $model.includeWithoutAnalysis)
                    .onChange(of: model.includeWithoutAnalysis) { _ in Task { await model.dryRun() } }
            }
        }
        if !p.warnings.isEmpty {
            Card(title: "Notes", symbol: "info.circle") {
                ForEach(p.warnings, id: \.self) { Text($0).font(.callout) }
            }
        }
        Card(title: "Playlists", symbol: "music.note.list") {
            ForEach(p.playlists) { pl in
                HStack {
                    Image(systemName: pl.is_folder ? "folder" : "music.note.list").foregroundStyle(.secondary)
                    Text(pl.path)
                    Spacer()
                    if !pl.is_folder { Text("\(pl.entries) tracks").foregroundStyle(.secondary) }
                    if pl.dropped > 0 { Text("(\(pl.dropped) left out)").foregroundStyle(.orange) }
                }
            }
        }
        Card(title: "Tracks", symbol: "waveform") {
            Table(p.tracks) {
                TableColumn("Title", value: \.title)
                TableColumn("Artist", value: \.artist)
                TableColumn("BPM") { Text($0.bpm).monospacedDigit() }.width(60)
                TableColumn("Length") { Text($0.length).monospacedDigit() }.width(55)
                TableColumn("Hot cues") { t in
                    Text(t.hot_cues_extended > t.hot_cues_legacy ? "\(t.hot_cues_legacy) of \(t.hot_cues_extended)" : "\(t.hot_cues_legacy)")
                        .foregroundStyle(t.hot_cues_extended > t.hot_cues_legacy ? Color.orange : Color.primary)
                }.width(70)
                TableColumn("Memory") { Text("\($0.memory_cues)") }.width(60)
                TableColumn("Analysis") { t in
                    Image(systemName: t.analysis_ok ? "checkmark.circle.fill" : "xmark.circle").foregroundStyle(t.analysis_ok ? .green : .red)
                }.width(60)
            }
            .frame(height: min(360, CGFloat(p.tracks.count) * 24 + 34))
            Text("“2 of 3” hot cues: the stick’s basic analysis only carries the first ones; older players show those.").font(.caption).foregroundStyle(.secondary)
        }
        Text("Experimental: no physical XDJ-RR test has been recorded yet. Try the stick on the player before relying on it at a gig.")
            .font(.caption).foregroundStyle(.secondary)
    }

    func summaryTitle(_ p: UsbPlan) -> String {
        switch p.action {
        case "write": return "Ready to convert"
        case "up_to_date": return "Already converted — nothing to do"
        case "keep_existing": return "Keeping the existing Device Library"
        default: return "Decision needed"
        }
    }

    func resultCard(_ r: UsbApplyReport) -> some View {
        Card(title: "Converted", symbol: "checkmark.seal.fill") {
            Text("Wrote \(r.wrote.joined(separator: " and ")). An independent reader checked \(r.verified_tracks) tracks and \(r.verified_playlists) playlists on the stick.")
            if let b = r.backup_dir { Text("The previous files are saved on the stick in \(b).").font(.caption).foregroundStyle(.secondary) }
            Button("Eject stick") { Task { await model.eject() } }.primaryAction()
        }
    }

    func verifyCard(_ v: UsbVerify) -> some View {
        Card(title: v.ok ? "Verification passed" : "Verification found problems", symbol: v.ok ? "checkmark.shield" : "xmark.shield") {
            Text("Device Library: \(v.report.legacy_tracks) tracks, \(v.report.legacy_playlists) playlists. OneLibrary: \(v.report.onelibrary_tracks.map(String.init) ?? "?") tracks.")
            ForEach(v.report.errors, id: \.self) { Text($0).foregroundStyle(.red).font(.callout) }
            ForEach(v.report.notes, id: \.self) { Text($0).foregroundStyle(.secondary).font(.callout) }
        }
    }
}

struct Pill: View {
    let text: String
    let on: Bool
    var body: some View {
        Text(text)
            .font(.caption)
            .padding(.horizontal, 8).padding(.vertical, 2)
            .background(Capsule().fill(on ? Color.accentColor.opacity(0.18) : Color.secondary.opacity(0.12)))
            .foregroundStyle(on ? Color.accentColor : Color.secondary)
    }
}

struct Stat: View {
    let value: String
    let label: String
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(value).font(.title3.bold()).monospacedDigit()
            Text(label).font(.caption).foregroundStyle(.secondary)
        }
    }
}
