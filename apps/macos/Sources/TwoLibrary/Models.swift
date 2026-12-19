import Foundation
import SwiftUI

// JSON shapes returned by the Rust core (see crates/bridge). Field names match
// the serde output, so they stay snake_case.

struct AgentStatus: Decodable, Equatable {
    var state: String
    var rekordbox_running: Bool?
    var djay_running: Bool?
    var last_plan: String?
    var pending_changes: Int?
    var conflicts: Int?
    var message: String
    var at: String?

    static let starting = AgentStatus(state: "blocked", rekordbox_running: nil, djay_running: nil, last_plan: nil, pending_changes: 0, conflicts: 0, message: "Starting…", at: nil)

    var label: String {
        switch state {
        case "ready": return "In sync"
        case "pending": return "Changes pending"
        case "conflict": return "Needs a decision"
        case "locked": return "Performance Lock"
        default: return "Not ready"
        }
    }

    var symbol: String {
        switch state {
        case "ready": return "checkmark.circle.fill"
        case "pending": return "arrow.triangle.2.circlepath.circle.fill"
        case "conflict": return "exclamationmark.triangle.fill"
        case "locked": return "lock.circle.fill"
        default: return "xmark.circle.fill"
        }
    }

    var tint: Color {
        switch state {
        case "ready": return .green
        case "pending": return .blue
        case "conflict": return .orange
        case "locked": return .secondary
        default: return .red
        }
    }
}

struct Config: Codable, Equatable {
    var rekordbox_db: String?
    var djay_db: String?
    var auto_sync: Bool
    var direction: String
    var playlist_direction: String?
    var initial_cues: String?
    var initial_playlists: String?
    var merge_playlists: Bool?
    var performance_lock: Bool
    var writes_consented: Bool
    var experimental_writes: Bool
    var create_missing_playlists: Bool
    var backup_retention_days: Int
    var start_at_login: Bool
    var match_by_metadata: Bool?
}

// MARK: USB

struct UsbVolume: Decodable, Identifiable, Equatable {
    var path: String
    var name: String
    var filesystem: String?
    var total_bytes: Int64?
    var available_bytes: Int64?
    var has_pioneer: Bool
    var has_onelibrary: Bool
    var has_legacy: Bool
    var converted: Bool
    var pending_recovery: Bool
    var id: String { path }

    var isFAT32: Bool {
        guard let f = filesystem?.lowercased() else { return false }
        return f == "msdos" || f == "fat32" || f == "vfat" || f == "fat"
    }

    var stateText: String {
        if pending_recovery { return "Interrupted conversion — recover" }
        if converted { return "Converted for older players" }
        if has_onelibrary && has_legacy { return "Has both libraries (not by TwoLibrary)" }
        if has_onelibrary { return "OneLibrary only — ready to convert" }
        if has_legacy { return "Device Library only" }
        if has_pioneer { return "Pioneer folder, no library" }
        return "No DJ library"
    }
}

struct UsbTrack: Decodable, Identifiable {
    var content_id: Int
    var title: String
    var artist: String
    var path: String
    var bpm_x100: Int
    var duration_s: Int
    var hot_cues_legacy: Int
    var hot_cues_extended: Int
    var memory_cues: Int
    var loops: Int
    var has_beat_grid: Bool
    var has_waveform: Bool
    var analysis_ok: Bool
    var id: Int { content_id }
    var bpm: String { bpm_x100 > 0 ? String(format: "%.2f", Double(bpm_x100) / 100) : "—" }
    var length: String { String(format: "%d:%02d", duration_s / 60, duration_s % 60) }
}

struct UsbSkipped: Decodable, Identifiable {
    var content_id: Int
    var title: String
    var reason: String
    var id: Int { content_id }
}

struct UsbPlaylist: Decodable, Identifiable {
    var id: Int
    var path: String
    var is_folder: Bool
    var entries: Int
    var dropped: Int
}

struct UsbExisting: Decodable {
    var kind: String
    var playlists: Int?
    var tracks: Int?
}

struct UsbPlan: Decodable {
    var plan_id: String
    var action: String
    var bytes_to_write: Int64
    var bytes_to_copy: Int64
    var filesystem: String?
    var existing: UsbExisting
    var tracks: [UsbTrack]
    var skipped: [UsbSkipped]
    var playlists: [UsbPlaylist]
    var warnings: [String]
    var history_plays_carried: Int
}

struct UsbApplyReport: Decodable {
    var plan_id: String
    var wrote: [String]
    var backup_dir: String?
    var verified_tracks: Int
    var verified_playlists: Int
}

struct UsbVerify: Decodable {
    struct Report: Decodable {
        var legacy_tracks: Int
        var legacy_playlists: Int
        var onelibrary_tracks: Int?
        var errors: [String]
        var notes: [String]
    }
    var ok: Bool
    var report: Report
}

// MARK: Libraries

struct CueView: Decodable, Hashable {
    var kind: String
    var pad: String?
    var start: String
    var end: String?
    var label: String?

    var text: String {
        var s = pad.map { "\($0) " } ?? ""
        s += start
        if let e = end { s += "–\(e)" }
        if let l = label, !l.isEmpty { s += " “\(l)”" }
        return s
    }
}

struct TrackRow: Decodable, Identifiable {
    var id: String
    var title: String
    var artist: String
    var album: String
    var duration: String
    var path: String?
    var streaming: Bool
    var cues: [CueView]
    var matched: Bool
    var cueSummary: String { cues.isEmpty ? "—" : cues.map(\.text).joined(separator: "  ") }
}

struct PlaylistRow: Decodable, Identifiable {
    var id: String
    var name: String
    var path: String
    var kind: String
    var depth: Int
    var entries: [String]
    var read_only_reason: String?
}

struct LibraryData: Decodable {
    var app: String
    var app_version: String?
    var db_path: String
    var write_status: String
    var tracks: [TrackRow]
    var playlists: [PlaylistRow]
    var warnings: [String]
}

// MARK: Sync

struct OpView: Decodable, Identifiable {
    var op_id: String
    var target: String
    var summary: String
    var reason: String
    /// "tracks", "cues", or "playlists".
    var domain: String?
    /// "import", "materialize", "cues", "create", "repair", "update", "rename", "move", "delete".
    var kind: String?
    var repair: Bool?
    var id: String { op_id }
    var isTrack: Bool { domain == "tracks" }
    var isCues: Bool { domain == "cues" }
    var isRepair: Bool { repair == true || kind == "repair" }
}

/// What a plan entry is about ("track_cue", "playlist", "playlist_entries", "track").
struct EntityTag: Decodable, Hashable {
    var type: String
    var isCues: Bool { type == "track_cue" || type == "track" }
}

struct PlanConflict: Decodable, Identifiable {
    var conflict_id: String
    var entity: EntityTag?
    var description: String
    /// "Artist – Title · hot cue A", "House / Deep".
    var label: String?
    var rekordbox_text: String?
    var djay_text: String?
    var isCues: Bool { entity?.isCues ?? false }
    var title: String { (label?.isEmpty == false ? label : nil) ?? description }
    /// First comparison of this cue or playlist: settled by choosing which
    /// app wins the first sync, not one by one.
    var initial: Bool?
    var id: String { conflict_id }
    var isInitial: Bool { initial == true }
}

struct PlanBlocked: Decodable, Identifiable, Hashable {
    var entity: EntityTag?
    var target: String
    var reason: String
    var summary: String
    var missing: [String]?
    var id: String { target + "|" + summary + "|" + reason }

    /// Permanent cross-app format limits (e.g. djay has no memory cues,
    /// rekordbox doesn't accept new playlists from outside yet).
    var isPermanentLimit: Bool {
        guard let m = missing, !m.isEmpty else { return false }
        if target == "djay" { return m.allSatisfy { $0 == "WriteMemoryCues" } }
        let rbTree: Set<String> = ["CreatePlaylist", "CreateFolder", "DeletePlaylist", "MovePlaylist"]
        return m.allSatisfy { rbTree.contains($0) }
    }
}

struct SyncPlan: Decodable {
    var plan_id: String
    var conflicts: [PlanConflict]
    var blocked: [PlanBlocked]
    var held: [PlanBlocked]
    var notes: [String]
}

struct SideSummary: Decodable {
    var app: String
    var app_version: String?
    var tracks: Int
    var cues: Int
    var playlists: Int
    var playlist_records: Int?
    var unlisted: Int?
    var inconsistent: Int?
    var incomplete_playlists: Int?
    var missing_media_items: Int?
    var index_problem: String?
    var write_status: String
    var warnings: [String]
}

struct ScanSummary: Decodable {
    var rekordbox: SideSummary
    var djay: SideSummary
    var matched: Int
    var ambiguous: Int
    var suggestions: Int
    var unmatched_rekordbox: Int
    var unmatched_djay: Int
    var playlists_paired: Int
    var sample_unmatched_rekordbox: [String]
    var sample_unmatched_djay: [String]
    var explanation: String?
    var matched_by: [String: Int]?
    var suggestion_list: [SuggestionRow]?

    /// "3,900 by file · 200 by title, artist and length · 23 confirmed by you"
    var matchedBreakdown: String {
        let names = ["existing_mapping": "from earlier syncs", "exact_path": "by file location", "content_hash": "by identical audio", "metadata": "by title, artist and length", "user_confirmed": "confirmed by you"]
        return (matched_by ?? [:]).sorted { $0.value > $1.value }
            .map { "\($0.value.formatted()) \(names[$0.key] ?? $0.key)" }
            .joined(separator: " · ")
    }
}

struct SuggestionRow: Decodable, Identifiable, Hashable {
    var rekordbox: String
    var djay: String
    var rekordbox_label: String
    var djay_label: String
    var reason: String
    var id: String { rekordbox + "|" + djay }
}

struct SidePlanResult: Decodable {
    var plan: SyncPlan
    var ops_view: [OpView]
    var scan: ScanSummary
    var first_sync: Bool?
    var direction: String?
    var playlist_direction: String?
    var rekordbox_running: Bool?
    var djay_running: Bool?
    var performance_lock: Bool?
    var permanent_limits: Int?
}

struct SyncApplyReport: Decodable {
    var applied: [String]
    var failed: [[String]]
    var sides_written: [String]
    var backups: [String]
}

struct BackupEntry: Decodable, Identifiable {
    var side: String
    var dir: String
    var created_unix: Int64
    var size_bytes: Int64
    var files: [String]
    var id: String { dir }
    var date: Date { Date(timeIntervalSince1970: TimeInterval(created_unix)) }
}

func bytes(_ n: Int64?) -> String {
    guard let n else { return "—" }
    return ByteCountFormatter.string(fromByteCount: n, countStyle: .file)
}
