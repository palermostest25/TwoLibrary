import SwiftUI

struct USBView: View {
    @StateObject private var usb = USBModel()

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Button("Choose stick…") { usb.chooseVolume() }
                if let v = usb.volume { Text(v.path).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }
                Spacer()
                if usb.busy { ProgressView().controlSize(.small) }
            }
            if usb.volume != nil {
                GroupBox("Stick") {
                    VStack(alignment: .leading, spacing: 4) {
                        let vol = usb.inspection["volume"] as? [String: Any]
                        Text("Filesystem: \(vol?["filesystem"] as? String ?? "unknown")  ·  Free: \(ByteCountFormatter.string(fromByteCount: Int64(vol?["available_bytes"] as? Int ?? 0), countStyle: .file))")
                        Text("OneLibrary: \(usb.inspection["has_onelibrary"] as? Bool == true ? "yes" : "no")  ·  Legacy export.pdb: \(usb.inspection["has_legacy"] as? Bool == true ? "yes" : "no")  ·  Analysis files: \(usb.inspection["anlz_files"] as? Int ?? 0)")
                        Text("Hardware preset: XDJ-RR (legacy Device Library only)")
                        ForEach((usb.inspection["notes"] as? [String]) ?? [], id: \.self) { Text($0).font(.caption).foregroundStyle(.orange) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                HStack {
                    Picker("If the stick already has a legacy library", selection: $usb.existingPolicy) {
                        Text("Ask").tag("ask"); Text("Keep it").tag("keep"); Text("Replace (with backup)").tag("replace"); Text("Merge (with backup)").tag("merge")
                    }
                    .frame(maxWidth: 380)
                    Toggle("Include tracks without analysis", isOn: $usb.includeWithoutAnalysis)
                }
                HStack {
                    Button("Dry run") { Task { await usb.dryRun() } }
                    Button("Convert") { Task { await usb.convert() } }.disabled(usb.plan?.action != "write")
                    Button("Verify") { Task { await usb.verify() } }
                    Button("Eject") { Task { await usb.eject() } }
                }
                .disabled(usb.busy)
            }
            if let p = usb.plan {
                GroupBox("Dry run \(p.plan_id)") {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(p.tracks.count) tracks · \(p.skipped.count) skipped · \(p.playlists.count) playlists · write \(ByteCountFormatter.string(fromByteCount: Int64(p.bytes_to_write), countStyle: .file)) · copy \(p.bytes_to_copy) bytes of audio")
                        Text("Result: \(p.action.replacingOccurrences(of: "_", with: " "))").bold()
                        ForEach(p.skipped) { s in Text("Skipped “\(s.title)”: \(s.reason)").font(.caption) }
                        ForEach(p.warnings, id: \.self) { Text($0).font(.caption).foregroundStyle(.orange) }
                        Text("Experimental: no physical XDJ-RR test has been recorded. Do not take this stick to a gig without testing it on the player.")
                            .font(.caption).foregroundStyle(.red)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if let m = usb.message { Text(m).font(.callout) }
        }
    }
}
