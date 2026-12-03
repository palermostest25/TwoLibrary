import Foundation
import SwiftUI

struct AgentStatus: Decodable, Equatable {
    var state: String
    var rekordbox_running: Bool?
    var djay_running: Bool?
    var last_plan: String?
    var pending_changes: Int?
    var conflicts: Int?
    var message: String
    var at: String?

    static let unknown = AgentStatus(state: "blocked", rekordbox_running: nil, djay_running: nil, last_plan: nil, pending_changes: 0, conflicts: 0, message: "Starting…", at: nil)

    var label: String {
        switch state {
        case "ready": return "Ready"
        case "pending": return "Pending"
        case "conflict": return "Conflict"
        case "locked": return "Performance Lock"
        default: return "Blocked"
        }
    }

    var symbol: String {
        switch state {
        case "ready": return "checkmark.circle"
        case "pending": return "clock"
        case "conflict": return "exclamationmark.triangle"
        case "locked": return "lock"
        default: return "xmark.octagon"
        }
    }

    var tint: Color {
        switch state {
        case "ready": return .green
        case "pending": return .orange
        case "conflict": return .yellow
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
    var performance_lock: Bool
    var writes_consented: Bool
    var experimental_writes: Bool
    var create_missing_playlists: Bool
    var backup_retention_days: Int
    var start_at_login: Bool
}

struct PlanOp: Decodable, Identifiable {
    var op_id: String
    var target: String
    var reason: String
    var id: String { op_id }
}

struct PlanConflict: Decodable, Identifiable {
    var conflict_id: String
    var description: String
    var id: String { conflict_id }
}

struct PlanBlocked: Decodable, Identifiable {
    var target: String
    var reason: String
    var summary: String
    var id: String { target + summary + reason }
}

struct SyncPlan: Decodable {
    var plan_id: String
    var ops: [PlanOp]
    var conflicts: [PlanConflict]
    var blocked: [PlanBlocked]
    var held: [PlanBlocked]
    var notes: [String]
}

struct SidePlanResult: Decodable {
    var plan: SyncPlan
}

struct StoredConflict: Decodable, Identifiable {
    struct Inner: Decodable {
        var conflict_id: String
        var description: String
    }
    var conflict: Inner
    var id: String { conflict.conflict_id }
}

struct JournalEntry: Decodable, Identifiable {
    var id: Int
    var at: String
    var kind: String
}

struct UsbPlanSummary: Decodable {
    struct Track: Decodable { var content_id: Int }
    struct Skipped: Decodable, Identifiable {
        var content_id: Int
        var title: String
        var reason: String
        var id: Int { content_id }
    }
    struct Playlist: Decodable, Identifiable {
        var id: Int
        var path: String
        var is_folder: Bool
        var entries: Int
        var dropped: Int
    }
    var plan_id: String
    var action: String
    var bytes_to_write: Int
    var bytes_to_copy: Int
    var filesystem: String?
    var tracks: [Track]
    var skipped: [Skipped]
    var playlists: [Playlist]
    var warnings: [String]
}
