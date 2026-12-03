using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace TwoLibrary;

public sealed partial class MainWindow : Window
{
    private string? _planId;
    private string? _usbPlanId;
    private bool _loadingSettings;
    private bool _quitting;

    /// <summary>Close for real (used by Quit).</summary>
    public void Shutdown()
    {
        _quitting = true;
        Close();
    }

    public MainWindow()
    {
        InitializeComponent();
        // Closing the window keeps the agent in the notification area.
        AppWindow.Closing += (s, e) => { if (!_quitting) { e.Cancel = true; AppWindow.Hide(); } };
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1000, 680));
        _ = LoadAsync();
    }

    public static string Label(string state) => state switch
    {
        "ready" => "Ready",
        "pending" => "Pending",
        "conflict" => "Conflict",
        "locked" => "Performance Lock",
        _ => "Blocked",
    };

    public void ShowStatus(JsonNode s)
    {
        var state = s["state"]?.GetValue<string>() ?? "blocked";
        StateLabel.Text = Label(state);
        StateMessage.Text = s["message"]?.GetValue<string>() ?? "";
        StateIcon.Glyph = state switch { "ready" => "", "pending" => "", "conflict" => "", "locked" => "", _ => "" };
        string R(string k) => s[k] is JsonNode n ? (n.GetValue<bool>() ? "open" : "closed") : "unknown";
        AppsLabel.Text = $"rekordbox: {R("rekordbox_running")}   djay Pro: {R("djay_running")}";
    }

    public void ShowSection(string tag)
    {
        foreach (var item in Nav.MenuItems.OfType<NavigationViewItem>())
            if ((string)item.Tag == tag) Nav.SelectedItem = item;
    }

    private void Nav_SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        var tag = (args.SelectedItem as NavigationViewItem)?.Tag as string ?? "overview";
        var panels = new Dictionary<string, FrameworkElement>
        {
            ["overview"] = OverviewPanel, ["libraries"] = LibrariesPanel, ["conflicts"] = ConflictsPanel,
            ["usb"] = UsbPanel, ["backups"] = BackupsPanel, ["settings"] = SettingsPanel,
        };
        foreach (var (k, p) in panels) p.Visibility = k == tag ? Visibility.Visible : Visibility.Collapsed;
        if (tag is "conflicts" or "backups" or "settings" or "libraries") _ = LoadAsync();
    }

    private async Task<JsonNode?> Run(string cmd, JsonObject? args = null)
    {
        Busy.IsActive = true;
        try { return await Bridge.CallAsync(cmd, args); }
        catch (Exception ex)
        {
            await new ContentDialog { Title = "Something needs attention", Content = ex.Message, CloseButtonText = "OK", XamlRoot = Content.XamlRoot }.ShowAsync();
            return null;
        }
        finally { Busy.IsActive = false; }
    }

    private async Task LoadAsync()
    {
        try
        {
            var cfg = await Bridge.CallAsync("config_get");
            if (cfg != null)
            {
                _loadingSettings = true;
                RekordboxPath.Text = cfg["rekordbox_db"]?.GetValue<string>() ?? "";
                DjayPath.Text = cfg["djay_db"]?.GetValue<string>() ?? "";
                AutoSync.IsOn = cfg["auto_sync"]?.GetValue<bool>() ?? false;
                CreateMissing.IsOn = cfg["create_missing_playlists"]?.GetValue<bool>() ?? false;
                PerfLock.IsOn = cfg["performance_lock"]?.GetValue<bool>() ?? false;
                Consent.IsOn = cfg["writes_consented"]?.GetValue<bool>() ?? false;
                Experimental.IsOn = cfg["experimental_writes"]?.GetValue<bool>() ?? false;
                AtLogin.IsOn = cfg["start_at_login"]?.GetValue<bool>() ?? false;
                Direction.SelectedItem = cfg["direction"]?.GetValue<string>() ?? "both";
                _loadingSettings = false;
            }
            var conflicts = await Bridge.CallAsync("conflicts") as JsonArray;
            ConflictList.ItemsSource = conflicts?.Select(c => $"{c?["conflict"]?["conflict_id"]}  {c?["conflict"]?["description"]}").ToList();
            var journal = await Bridge.CallAsync("journal", new JsonObject { ["limit"] = 50 }) as JsonArray;
            JournalList.ItemsSource = journal?.Select(j => $"{j?["at"]}  {j?["kind"]}").ToList();
        }
        catch (Exception) { /* status header reports configuration problems */ }
    }

    private async void Sync_Click(object sender, RoutedEventArgs e)
    {
        var r = await Run("sync_plan");
        if (r == null) return;
        var p = r["plan"]!;
        _planId = p["plan_id"]!.GetValue<string>();
        var lines = new List<string> { $"Plan {_planId}: {p["ops"]!.AsArray().Count} changes to write, {p["conflicts"]!.AsArray().Count} conflicts, {p["blocked"]!.AsArray().Count} pending (not validated)" };
        lines.AddRange(p["conflicts"]!.AsArray().Select(c => "  conflict: " + c?["description"]));
        lines.AddRange(p["blocked"]!.AsArray().Take(30).Select(b => $"  pending: {b?["summary"]} — {b?["reason"]}"));
        lines.AddRange(p["notes"]!.AsArray().Take(20).Select(n => "  note: " + n));
        PlanText.Text = string.Join("\n", lines);
        ApplyButton.Content = p["ops"]!.AsArray().Count > 0 ? "Write previewed changes" : "Record reconciled state";
        ApplyButton.Visibility = Visibility.Visible;
    }

    private async void Apply_Click(object sender, RoutedEventArgs e)
    {
        if (_planId == null) return;
        var r = await Run("sync_apply", new JsonObject { ["plan_id"] = _planId });
        if (r != null) PlanText.Text = "Done: " + r.ToJsonString(new JsonSerializerOptions { WriteIndented = true });
        ApplyButton.Visibility = Visibility.Collapsed;
        _planId = null;
    }

    public async void SwitchTo(string side)
    {
        var r = await Run("switch", new JsonObject { ["to"] = side, ["timeout_secs"] = 900, ["launch"] = true });
        if (r != null) PlanText.Text = string.Join("\n", r["notes"]!.AsArray().Select(n => n!.GetValue<string>()));
    }

    private void OpenRekordbox_Click(object sender, RoutedEventArgs e) => SwitchTo("rekordbox");
    private void OpenDjay_Click(object sender, RoutedEventArgs e) => SwitchTo("djay");
    private void ShowUsb_Click(object sender, RoutedEventArgs e) => ShowSection("usb");

    private async void SaveRekordbox_Click(object sender, RoutedEventArgs e) => await Run("config_set", new JsonObject { ["rekordbox_db"] = RekordboxPath.Text.Trim() });
    private async void SaveDjay_Click(object sender, RoutedEventArgs e) => await Run("config_set", new JsonObject { ["djay_db"] = DjayPath.Text.Trim() });

    private async void Doctor_Click(object sender, RoutedEventArgs e)
    {
        var r = await Run("doctor");
        if (r != null) DoctorText.Text = r.ToJsonString(new JsonSerializerOptions { WriteIndented = true });
    }

    private async Task ExportXml(string from)
    {
        var picker = new Windows.Storage.Pickers.FileSavePicker { SuggestedFileName = "rekordbox" };
        picker.FileTypeChoices.Add("rekordbox XML", new List<string> { ".xml" });
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        var file = await picker.PickSaveFileAsync();
        if (file != null) await Run("xml_export", new JsonObject { ["from"] = from, ["out"] = file.Path });
    }

    private async void XmlRb_Click(object sender, RoutedEventArgs e) => await ExportXml("rekordbox");
    private async void XmlDj_Click(object sender, RoutedEventArgs e) => await ExportXml("djay");

    private async Task Resolve(string keep)
    {
        if (ConflictList.SelectedItem is not string s) return;
        var id = s.Split(' ', 2)[0];
        await Run("resolve_conflict", new JsonObject { ["conflict_id"] = id, ["keep"] = keep });
        await LoadAsync();
    }

    private async void KeepRb_Click(object sender, RoutedEventArgs e) => await Resolve("rekordbox");
    private async void KeepDj_Click(object sender, RoutedEventArgs e) => await Resolve("djay");

    private static string Pretty(JsonNode? n) => n?.ToJsonString(new JsonSerializerOptions { WriteIndented = true }) ?? "";

    private async void UsbInspect_Click(object sender, RoutedEventArgs e) => UsbText.Text = Pretty(await Run("usb_inspect", new JsonObject { ["volume"] = UsbVolume.Text.Trim() }));

    private async void UsbPlan_Click(object sender, RoutedEventArgs e)
    {
        var opts = new JsonObject
        {
            ["convert"] = new JsonObject { ["include_without_analysis"] = UsbNoAnalysis.IsChecked == true },
            ["existing"] = (UsbExisting.SelectedItem as string) ?? "ask",
            ["profile"] = "xdj-rr",
        };
        var p = await Run("usb_plan", new JsonObject { ["volume"] = UsbVolume.Text.Trim(), ["options"] = opts });
        if (p == null) return;
        _usbPlanId = p["plan_id"]!.GetValue<string>();
        UsbConvert.IsEnabled = p["action"]!.GetValue<string>() == "write";
        var lines = new List<string>
        {
            $"Dry run {_usbPlanId}: {p["action"]}",
            $"{p["tracks"]!.AsArray().Count} tracks, {p["skipped"]!.AsArray().Count} skipped, {p["playlists"]!.AsArray().Count} playlists; write {p["bytes_to_write"]} bytes, copy {p["bytes_to_copy"]} bytes",
        };
        lines.AddRange(p["skipped"]!.AsArray().Select(s => $"  skipped {s?["title"]}: {s?["reason"]}"));
        lines.AddRange(p["warnings"]!.AsArray().Select(w => "  warning: " + w));
        UsbText.Text = string.Join("\n", lines);
    }

    private async void UsbApply_Click(object sender, RoutedEventArgs e)
    {
        if (_usbPlanId == null) return;
        var r = await Run("usb_apply", new JsonObject { ["plan_id"] = _usbPlanId });
        if (r != null) UsbText.Text = "Converted and verified with an independent parser.\nTest the stick on the player before relying on it.\n\n" + Pretty(r);
        UsbConvert.IsEnabled = false;
    }

    private async void UsbVerify_Click(object sender, RoutedEventArgs e) => UsbText.Text = Pretty(await Run("usb_verify", new JsonObject { ["volume"] = UsbVolume.Text.Trim() }));
    private async void UsbEject_Click(object sender, RoutedEventArgs e) => UsbText.Text = Pretty(await Run("usb_eject", new JsonObject { ["volume"] = UsbVolume.Text.Trim() }));

    private async void Setting_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSettings) return;
        await Run("config_set", new JsonObject
        {
            ["auto_sync"] = AutoSync.IsOn,
            ["create_missing_playlists"] = CreateMissing.IsOn,
            ["performance_lock"] = PerfLock.IsOn,
            ["writes_consented"] = Consent.IsOn,
            ["experimental_writes"] = Experimental.IsOn,
            ["start_at_login"] = AtLogin.IsOn,
        });
        StartupRegistration.Apply(AtLogin.IsOn);
    }

    private async void Direction_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingSettings || Direction.SelectedItem is not string d) return;
        await Run("config_set", new JsonObject { ["direction"] = d });
    }

    private void SaveKeys_Click(object sender, RoutedEventArgs e)
    {
        if (RbKey.Password.Length > 0) Secrets.Set("rekordbox", RbKey.Password);
        if (OlKey.Password.Length > 0) Secrets.Set("onelibrary", OlKey.Password);
        RbKey.Password = OlKey.Password = "";
    }

    private void ForgetKeys_Click(object sender, RoutedEventArgs e) => Secrets.Forget();
}

/// <summary>Opt-in start at sign-in via the per-user Run key (no admin rights).</summary>
public static class StartupRegistration
{
    public static void Apply(bool enabled)
    {
        using var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", writable: true);
        if (key == null) return;
        if (enabled) key.SetValue("TwoLibrary", $"\"{Environment.ProcessPath}\"");
        else key.DeleteValue("TwoLibrary", throwOnMissingValue: false);
    }
}
