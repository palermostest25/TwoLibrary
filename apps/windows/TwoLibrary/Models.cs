using System.Text.Json;
using System.Text.Json.Nodes;

namespace TwoLibrary;

// JSON shapes returned by the Rust core (crates/bridge), snake_case on the wire.

public static class Json
{
    public static readonly JsonSerializerOptions Options = new() { PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower, PropertyNameCaseInsensitive = true };

    public static T? As<T>(this JsonNode? n) => n == null ? default : n.Deserialize<T>(Options);

    public static string Bytes(long? n)
    {
        if (n is not long b) return "—";
        string[] u = { "B", "KB", "MB", "GB", "TB" };
        double v = b; int i = 0;
        while (v >= 1000 && i < u.Length - 1) { v /= 1000; i++; }
        return i == 0 ? $"{b} B" : $"{v:0.#} {u[i]}";
    }
}

public class UsbVolume
{
    public string Path { get; set; } = "";
    public string Name { get; set; } = "";
    public string? Filesystem { get; set; }
    public long? TotalBytes { get; set; }
    public long? AvailableBytes { get; set; }
    public bool HasPioneer { get; set; }
    public bool HasOnelibrary { get; set; }
    public bool HasLegacy { get; set; }
    public bool Converted { get; set; }
    public bool PendingRecovery { get; set; }

    public bool IsFat32 => Filesystem is string f && (f.Equals("FAT32", StringComparison.OrdinalIgnoreCase) || f.Equals("FAT", StringComparison.OrdinalIgnoreCase) || f.Equals("msdos", StringComparison.OrdinalIgnoreCase));
    public string Title => string.IsNullOrEmpty(Name) ? Path : $"{Name} ({Path.TrimEnd('\\')})";
    public string StateText =>
        PendingRecovery ? "Interrupted conversion — recover" :
        Converted ? "Converted for older players" :
        HasOnelibrary && HasLegacy ? "Has both libraries (not by TwoLibrary)" :
        HasOnelibrary ? "OneLibrary only — ready to convert" :
        HasLegacy ? "Device Library only" :
        HasPioneer ? "Pioneer folder, no library" : "No DJ library";
    public string Details => $"{Filesystem ?? "?"} · {Json.Bytes(AvailableBytes)} free of {Json.Bytes(TotalBytes)}";
    public string Glyph => Converted ? "" : "";
}

public class UsbTrack
{
    public int ContentId { get; set; }
    public string Title { get; set; } = "";
    public string Artist { get; set; } = "";
    public string Path { get; set; } = "";
    public int BpmX100 { get; set; }
    public int DurationS { get; set; }
    public int HotCuesLegacy { get; set; }
    public int HotCuesExtended { get; set; }
    public int MemoryCues { get; set; }
    public int Loops { get; set; }
    public bool HasBeatGrid { get; set; }
    public bool HasWaveform { get; set; }
    public bool AnalysisOk { get; set; }

    public string Bpm => BpmX100 > 0 ? (BpmX100 / 100.0).ToString("0.00") : "—";
    public string Length => $"{DurationS / 60}:{DurationS % 60:00}";
    public string HotCues => HotCuesExtended > HotCuesLegacy ? $"{HotCuesLegacy} of {HotCuesExtended}" : HotCuesLegacy.ToString();
    public string Analysis => AnalysisOk ? "✓" : "✗ missing";
}

public class UsbSkipped
{
    public int ContentId { get; set; }
    public string Title { get; set; } = "";
    public string Reason { get; set; } = "";
    public string Text => $"{Title}: {Reason}";
}

public class UsbPlaylist
{
    public int Id { get; set; }
    public string Path { get; set; } = "";
    public bool IsFolder { get; set; }
    public int Entries { get; set; }
    public int Dropped { get; set; }
    public string Text => IsFolder ? $"📁 {Path}" : $"♫ {Path} — {Entries} tracks" + (Dropped > 0 ? $" ({Dropped} left out)" : "");
}

public class UsbExisting
{
    public string Kind { get; set; } = "";
    public int? Playlists { get; set; }
    public int? Tracks { get; set; }
}

public class UsbPlan
{
    public string PlanId { get; set; } = "";
    public string Action { get; set; } = "";
    public long BytesToWrite { get; set; }
    public long BytesToCopy { get; set; }
    public UsbExisting Existing { get; set; } = new();
    public List<UsbTrack> Tracks { get; set; } = new();
    public List<UsbSkipped> Skipped { get; set; } = new();
    public List<UsbPlaylist> Playlists { get; set; } = new();
    public List<string> Warnings { get; set; } = new();
    public int HistoryPlaysCarried { get; set; }

    public string Headline => Action switch
    {
        "write" => "Ready to convert",
        "up_to_date" => "Already converted — nothing to do",
        "keep_existing" => "Keeping the existing Device Library",
        _ => "Decision needed: this stick already has a Device Library",
    };
    public string Summary => $"{Tracks.Count} tracks · {Playlists.Count(p => !p.IsFolder)} playlists · {Skipped.Count} skipped · {Json.Bytes(BytesToWrite)} to write · {Json.Bytes(BytesToCopy)} audio copied";
}

public class UsbApplyReport
{
    public string PlanId { get; set; } = "";
    public List<string> Wrote { get; set; } = new();
    public string? BackupDir { get; set; }
    public int VerifiedTracks { get; set; }
    public int VerifiedPlaylists { get; set; }
}

public class CueView
{
    public string Kind { get; set; } = "";
    public string? Pad { get; set; }
    public string Start { get; set; } = "";
    public string? End { get; set; }
    public string? Label { get; set; }
    public override string ToString() => (Pad != null ? Pad + " " : "") + Start + (End != null ? "–" + End : "") + (string.IsNullOrEmpty(Label) ? "" : $" “{Label}”");
}

public class TrackRow
{
    public string Id { get; set; } = "";
    public string Title { get; set; } = "";
    public string Artist { get; set; } = "";
    public string Album { get; set; } = "";
    public string Duration { get; set; } = "";
    public string? Path { get; set; }
    public bool Streaming { get; set; }
    public List<CueView> Cues { get; set; } = new();
    public bool Matched { get; set; }
    public string CueSummary => Cues.Count == 0 ? "—" : string.Join("  ", Cues.Select(c => c.ToString()));
    public string BothApps => Matched ? "🔗" : "";
}

public class PlaylistRow
{
    public string Id { get; set; } = "";
    public string Name { get; set; } = "";
    public string Path { get; set; } = "";
    public string Kind { get; set; } = "";
    public int Depth { get; set; }
    public List<string> Entries { get; set; } = new();
    public string? ReadOnlyReason { get; set; }
    public string Text => (Kind == "folder" ? "📁 " : Kind == "smart" ? "⚙ " : "♫ ") + Path + (Kind == "folder" ? "" : $" — {Entries.Count}") + (ReadOnlyReason != null ? " 🔒" : "");
}

public class LibraryData
{
    public string App { get; set; } = "";
    public string? AppVersion { get; set; }
    public string DbPath { get; set; } = "";
    public string WriteStatus { get; set; } = "";
    public List<TrackRow> Tracks { get; set; } = new();
    public List<PlaylistRow> Playlists { get; set; } = new();
    public List<string> Warnings { get; set; } = new();
}

public class BackupEntry
{
    public string Side { get; set; } = "";
    public string Dir { get; set; } = "";
    public long CreatedUnix { get; set; }
    public long SizeBytes { get; set; }
    public List<string> Files { get; set; } = new();
    public string Text => $"{DateTimeOffset.FromUnixTimeSeconds(CreatedUnix).LocalDateTime:g} · {(Side == "djay" ? "djay Pro" : "rekordbox")} · {Json.Bytes(SizeBytes)}";
}

public class LineItem
{
    public string Title { get; set; } = "";
    public string Detail { get; set; } = "";
    public string Id { get; set; } = "";
}
