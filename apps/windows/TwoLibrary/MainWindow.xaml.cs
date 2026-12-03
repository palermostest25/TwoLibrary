using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace TwoLibrary;

public sealed partial class MainWindow : Window
{
    private bool _loadingSettings;
    private bool _quitting;
    private string? _usbVolume;
    private UsbPlan? _usbPlan;
    private string? _syncPlanId;
    private string? _initialWinner;
    private bool _rbRunning, _djRunning, _loadingSync;
    private static readonly string[] DirectionValues = { "both", "rekordbox_to_djay", "djay_to_rekordbox" };
    private LibraryData? _library;
    private List<UsbVolume> _volumes = new();
    private readonly Dictionary<string, FrameworkElement> _panels;

    public MainWindow()
    {
        InitializeComponent();
        _panels = new()
        {
            ["home"] = HomePanel, ["usb"] = UsbPanel, ["libraries"] = LibrariesPanel, ["sync"] = SyncPanel,
            ["conflicts"] = ConflictsPanel, ["backups"] = BackupsPanel, ["settings"] = SettingsPanel,
        };
        // Closing the window keeps the agent in the notification area.
        AppWindow.Closing += (s, e) => { if (!_quitting) { e.Cancel = true; AppWindow.Hide(); } };
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1200, 780));
        var start = Environment.GetEnvironmentVariable("TWOLIBRARY_START_PANE");
        _ = InitAsync(start);
    }

    private async Task InitAsync(string? startPane)
    {
        await LoadSettingsAsync();
        await RefreshVolumesAsync();
        if (!string.IsNullOrEmpty(startPane)) ShowSection(startPane);
        // Poll for sticks being plugged in or removed.
        var timer = DispatcherQueue.CreateTimer();
        timer.Interval = TimeSpan.FromSeconds(4);
        timer.Tick += async (s, e) => await RefreshVolumesAsync(quiet: true);
        timer.Start();
    }

    public void Shutdown()
    {
        _quitting = true;
        Close();
    }

    public static string Label(string state) => state switch
    {
        "ready" => "In sync",
        "pending" => "Changes pending",
        "conflict" => "Needs a decision",
        "locked" => "Performance Lock",
        _ => "Not ready",
    };

    public void ShowStatus(JsonNode s)
    {
        var state = s["state"]?.GetValue<string>() ?? "blocked";
        StateLabel.Text = Label(state);
        StateMessage.Text = s["message"]?.GetValue<string>() ?? "";
        StateIcon.Glyph = state switch { "ready" => "", "pending" => "", "conflict" => "", "locked" => "", _ => "" };
        string R(string k) => s[k] is JsonNode n ? (n.GetValue<bool>() ? "open" : "closed") : "unknown";
        AppsLabel.Text = $"rekordbox: {R("rekordbox_running")}   ·   djay Pro: {R("djay_running")}";
        _rbRunning = s["rekordbox_running"]?.GetValue<bool>() == true;
        _djRunning = s["djay_running"]?.GetValue<bool>() == true;
        RbState.Text = $"rekordbox is {R("rekordbox_running")}";
        DjState.Text = $"djay Pro is {R("djay_running")}";
    }

    public void ShowSection(string tag)
    {
        foreach (var item in Nav.MenuItems.OfType<NavigationViewItem>())
            if ((string)item.Tag == tag) Nav.SelectedItem = item;
    }

    private async void Nav_SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        var tag = (args.SelectedItem as NavigationViewItem)?.Tag as string ?? "home";
        foreach (var (k, p) in _panels) p.Visibility = k == tag ? Visibility.Visible : Visibility.Collapsed;
        switch (tag)
        {
            case "libraries": if (_library == null) await LoadLibraryAsync(); break;
            case "sync": if (_syncPlanId == null) await PlanSyncAsync(null); break;
            case "conflicts": await LoadConflictsAsync(); break;
            case "backups": await LoadBackupsAsync(); break;
            case "settings": await LoadSettingsAsync(); break;
        }
    }

    // ---------------------------------------------------------------- helpers

    private async Task<T?> Run<T>(string label, Func<Task<T?>> work, bool quiet = false)
    {
        if (!quiet) { Busy.IsActive = true; BusyText.Text = label; }
        try { return await work(); }
        catch (Exception ex)
        {
            if (!quiet) await Alert(ex.Message);
            return default;
        }
        finally { if (!quiet) { Busy.IsActive = false; BusyText.Text = ""; } }
    }

    private async Task Alert(string message)
    {
        if (Content.XamlRoot == null) return;
        await new ContentDialog { Title = "TwoLibrary", Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap }, CloseButtonText = "OK", XamlRoot = Content.XamlRoot }.ShowAsync();
    }

    private async Task<bool> Confirm(string title, string message, string primary)
    {
        var r = await new ContentDialog
        {
            Title = title,
            Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap },
            PrimaryButtonText = primary,
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
            XamlRoot = Content.XamlRoot,
        }.ShowAsync();
        return r == ContentDialogResult.Primary;
    }

    private void Info(InfoBar bar, InfoBarSeverity sev, string title, string message)
    {
        bar.Severity = sev;
        bar.Title = title;
        bar.Message = message;
        bar.IsOpen = true;
    }

    // ---------------------------------------------------------------- home / settings

    private async Task LoadSettingsAsync()
    {
        var cfg = await Run("Loading settings…", () => Bridge.CallAsync("config_get"), quiet: true);
        if (cfg == null) return;
        _loadingSettings = true;
        RbPath.Text = cfg["rekordbox_db"]?.GetValue<string>() ?? "No rekordbox library found in the usual place.";
        DjPath.Text = cfg["djay_db"]?.GetValue<string>() ?? "No djay library found in the usual place.";
        Experimental.IsOn = cfg["experimental_writes"]?.GetValue<bool>() ?? false;
        AutoSync.IsOn = cfg["auto_sync"]?.GetValue<bool>() ?? false;
        CreateMissing.IsOn = cfg["create_missing_playlists"]?.GetValue<bool>() ?? false;
        PerfLock.IsOn = cfg["performance_lock"]?.GetValue<bool>() ?? false;
        AtLogin.IsOn = cfg["start_at_login"]?.GetValue<bool>() ?? false;
        var dir = cfg["direction"]?.GetValue<string>() ?? "both";
        Direction.SelectedItem = Direction.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == dir);
        _loadingSettings = false;
    }

    private async Task ChooseLibrary(string key, string ext)
    {
        var picker = new Windows.Storage.Pickers.FileOpenPicker();
        picker.FileTypeFilter.Add(ext);
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        var file = await picker.PickSingleFileAsync();
        if (file == null) return;
        await Run("Saving…", () => Bridge.CallAsync("config_set", new JsonObject { [key] = file.Path }));
        _library = null;
        await LoadSettingsAsync();
    }

    private async void ChooseRekordbox_Click(object sender, RoutedEventArgs e) => await ChooseLibrary("rekordbox_db", ".db");
    private async void ChooseDjay_Click(object sender, RoutedEventArgs e) => await ChooseLibrary("djay_db", ".db");
    private void ShowUsb_Click(object sender, RoutedEventArgs e) => ShowSection("usb");
    private void GoSync_Click(object sender, RoutedEventArgs e) => ShowSection("sync");

    public async void SwitchTo(string side)
    {
        await Run("Waiting for the other app to quit…", () => Bridge.CallAsync("switch", new JsonObject { ["to"] = side, ["timeout_secs"] = 900, ["launch"] = true }));
    }

    private void OpenRekordbox_Click(object sender, RoutedEventArgs e) => SwitchTo("rekordbox");
    private void OpenDjay_Click(object sender, RoutedEventArgs e) => SwitchTo("djay");

    private async void Setting_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSettings) return;
        await Run("Saving…", () => Bridge.CallAsync("config_set", new JsonObject
        {
            ["experimental_writes"] = Experimental.IsOn,
            ["auto_sync"] = AutoSync.IsOn,
            ["create_missing_playlists"] = CreateMissing.IsOn,
            ["performance_lock"] = PerfLock.IsOn,
            ["start_at_login"] = AtLogin.IsOn,
        }));
        StartupRegistration.Apply(AtLogin.IsOn);
    }

    private async void Direction_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingSettings || Direction.SelectedItem is not ComboBoxItem item) return;
        await Run("Saving…", () => Bridge.CallAsync("config_set", new JsonObject { ["direction"] = (string)item.Tag }));
    }

    private void SaveKeys_Click(object sender, RoutedEventArgs e)
    {
        if (RbKey.Password.Length > 0) Secrets.Set("rekordbox", RbKey.Password);
        if (OlKey.Password.Length > 0) Secrets.Set("onelibrary", OlKey.Password);
        RbKey.Password = OlKey.Password = "";
    }

    private void ForgetKeys_Click(object sender, RoutedEventArgs e) => Secrets.Forget();

    // ---------------------------------------------------------------- USB

    private async Task RefreshVolumesAsync(bool quiet = false)
    {
        var vols = await Run("Looking for USB sticks…", () => Bridge.CallAsync<List<UsbVolume>>("usb_volumes"), quiet);
        if (vols == null) return;
        var changed = vols.Count != _volumes.Count || vols.Zip(_volumes).Any(p => p.First.Path != p.Second.Path || p.First.Converted != p.Second.Converted || p.First.HasLegacy != p.Second.HasLegacy);
        if (!changed && quiet) return;
        _volumes = vols;
        VolumeList.ItemsSource = vols;
        HomeSticks.ItemsSource = vols.Where(v => v.HasPioneer).ToList();
        HomeNoSticks.Visibility = vols.Any(v => v.HasPioneer) ? Visibility.Collapsed : Visibility.Visible;
        if (_usbVolume != null && vols.FirstOrDefault(v => v.Path == _usbVolume) is UsbVolume cur)
        {
            VolumeList.SelectedItem = cur;
        }
        else if (vols.FirstOrDefault(v => v.HasOnelibrary) is UsbVolume first)
        {
            VolumeList.SelectedItem = first;
        }
        else
        {
            _usbVolume = null;
            UsbDetail.Visibility = Visibility.Collapsed;
            UsbEmpty.Visibility = Visibility.Visible;
        }
    }

    private async void RefreshVolumes_Click(object sender, RoutedEventArgs e) => await RefreshVolumesAsync();

    private async void VolumeList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (VolumeList.SelectedItem is not UsbVolume v) return;
        var same = v.Path == _usbVolume;
        _usbVolume = v.Path;
        UsbEmpty.Visibility = Visibility.Collapsed;
        UsbDetail.Visibility = Visibility.Visible;
        UsbTitle.Text = v.Title;
        UsbSubtitle.Text = $"{v.StateText} · {v.Details} · preset: XDJ-RR";
        UsbFatWarning.IsOpen = !v.IsFat32;
        UsbRecoverButton.Visibility = v.PendingRecovery ? Visibility.Visible : Visibility.Collapsed;
        UsbVerifyButton.IsEnabled = v.HasLegacy;
        if (!same) UsbInfo.IsOpen = false;
        if (v.HasOnelibrary || v.HasLegacy) await DryRunAsync();
        else ShowPlan(null, "This drive has no djay or rekordbox library.");
    }

    private JsonObject UsbOptions() => new()
    {
        ["convert"] = new JsonObject { ["include_without_analysis"] = UsbNoAnalysis.IsChecked == true },
        ["existing"] = (UsbExisting.SelectedItem as ComboBoxItem)?.Tag as string ?? "ask",
        ["profile"] = "xdj-rr",
    };

    private async Task DryRunAsync()
    {
        if (_usbVolume == null) return;
        Busy.IsActive = true; BusyText.Text = "Reading the stick…";
        try
        {
            var plan = await Bridge.CallAsync<UsbPlan>("usb_plan", new JsonObject { ["volume"] = _usbVolume, ["options"] = UsbOptions() });
            ShowPlan(plan, null);
        }
        catch (Exception ex) { ShowPlan(null, ex.Message); }
        finally { Busy.IsActive = false; BusyText.Text = ""; }
    }

    private void ShowPlan(UsbPlan? p, string? error)
    {
        _usbPlan = p;
        if (p == null)
        {
            UsbHeadline.Text = error != null ? "Can't read this stick" : "";
            UsbSummary.Text = error ?? "";
            UsbConvertButton.IsEnabled = false;
            UsbTracks.ItemsSource = null;
            UsbPlaylists.ItemsSource = null;
            UsbSkipped.ItemsSource = null;
            UsbWarnings.ItemsSource = null;
            UsbDecision.Visibility = Visibility.Collapsed;
            return;
        }
        UsbHeadline.Text = p.Headline;
        UsbSummary.Text = p.Summary + (p.HistoryPlaysCarried > 0 ? $" · {p.HistoryPlaysCarried} recorded plays kept" : "");
        UsbConvertButton.IsEnabled = p.Action == "write";
        UsbConvertButton.Content = p.Action == "up_to_date" ? "Up to date" : "Convert";
        var decision = p.Existing.Kind is "foreign" or "ours_modified";
        UsbDecision.Visibility = decision ? Visibility.Visible : Visibility.Collapsed;
        UsbDecisionText.Text = p.Existing.Kind == "ours_modified"
            ? "The Device Library changed since TwoLibrary wrote it (a player may have added history, or rekordbox exported to it)."
            : $"This stick already has a Device Library with {p.Existing.Playlists?.ToString() ?? "?"} playlists and {p.Existing.Tracks?.ToString() ?? "?"} tracks written by something else.";
        UsbSkippedHeader.Visibility = p.Skipped.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        UsbSkipped.ItemsSource = p.Skipped;
        UsbWarnings.ItemsSource = p.Warnings;
        UsbPlaylists.ItemsSource = p.Playlists;
        UsbTracks.ItemsSource = p.Tracks;
    }

    private async void UsbOption_Changed(object sender, RoutedEventArgs e) => await DryRunAsync();

    private async void UsbConvert_Click(object sender, RoutedEventArgs e)
    {
        if (_usbPlan is not UsbPlan p || p.Action != "write") return;
        if (!await Confirm("Convert this stick for older players?",
                "TwoLibrary adds a Device Library (export.pdb) next to the OneLibrary database. Your music, analysis files and the OneLibrary database are not changed, and anything it replaces is backed up on the stick first.",
                "Convert")) return;
        var r = await Run("Converting and verifying…", () => Bridge.CallAsync<UsbApplyReport>("usb_apply", new JsonObject { ["plan_id"] = p.PlanId }));
        if (r != null)
        {
            Info(UsbInfo, InfoBarSeverity.Success, "Converted",
                $"Wrote {string.Join(" and ", r.Wrote)}. An independent reader checked {r.VerifiedTracks} tracks and {r.VerifiedPlaylists} playlists on the stick." + (r.BackupDir != null ? $" Previous files saved in {r.BackupDir}." : ""));
            await RefreshVolumesAsync();
            await DryRunAsync();
        }
    }

    private async void UsbVerify_Click(object sender, RoutedEventArgs e)
    {
        if (_usbVolume == null) return;
        var r = await Run("Verifying…", () => Bridge.CallAsync("usb_verify", new JsonObject { ["volume"] = _usbVolume }));
        if (r == null) return;
        var ok = r["ok"]?.GetValue<bool>() == true;
        var rep = r["report"]!;
        var lines = new List<string> { $"Device Library: {rep["legacy_tracks"]} tracks, {rep["legacy_playlists"]} playlists." };
        lines.AddRange(rep["errors"]!.AsArray().Select(x => "Problem: " + x));
        lines.AddRange(rep["notes"]!.AsArray().Select(x => x!.ToString()));
        Info(UsbInfo, ok ? InfoBarSeverity.Success : InfoBarSeverity.Error, ok ? "Verification passed" : "Verification found problems", string.Join(" ", lines));
    }

    private async void UsbRecover_Click(object sender, RoutedEventArgs e)
    {
        if (_usbVolume == null) return;
        var r = await Run("Recovering…", () => Bridge.CallAsync("usb_recover", new JsonObject { ["volume"] = _usbVolume }));
        if (r != null) Info(UsbInfo, InfoBarSeverity.Informational, "Recovery", r["outcome"]?.ToString() ?? r.ToJsonString());
        await RefreshVolumesAsync();
    }

    private async void UsbEject_Click(object sender, RoutedEventArgs e)
    {
        if (_usbVolume == null) return;
        if (await Run("Ejecting…", () => Bridge.CallAsync("usb_eject", new JsonObject { ["volume"] = _usbVolume })) != null)
        {
            Info(UsbInfo, InfoBarSeverity.Success, "Ejected", "You can remove the stick now.");
            _usbVolume = null;
            await RefreshVolumesAsync();
        }
    }

    // ---------------------------------------------------------------- libraries

    private string LibSideValue => (LibSide.SelectedItem as string) ?? "rekordbox";

    private async Task LoadLibraryAsync()
    {
        var side = LibSideValue;
        try
        {
            Busy.IsActive = true; BusyText.Text = $"Reading {side}…";
            _library = await Bridge.CallAsync<LibraryData>("library_browse", new JsonObject { ["side"] = side });
            LibHeader.Text = $"{_library!.App} {_library.AppVersion} — {_library.Tracks.Count} tracks · {_library.Tracks.Count(t => t.Matched)} in both apps · {_library.Playlists.Count} playlists";
            LibStatus.Text = _library.DbPath + "\n" + _library.WriteStatus;
        }
        catch (Exception ex)
        {
            _library = null;
            LibHeader.Text = "Can't read this library";
            LibStatus.Text = ex.Message;
        }
        finally { Busy.IsActive = false; BusyText.Text = ""; }
        ApplyLibraryFilter();
    }

    private void ApplyLibraryFilter()
    {
        var q = (LibSearch.Text ?? "").Trim().ToLowerInvariant();
        var playlists = (LibMode.SelectedItem as string) == "Playlists";
        LibTracks.Visibility = playlists ? Visibility.Collapsed : Visibility.Visible;
        LibPlaylists.Visibility = playlists ? Visibility.Visible : Visibility.Collapsed;
        if (_library == null) { LibTracks.ItemsSource = null; LibPlaylists.ItemsSource = null; return; }
        LibTracks.ItemsSource = _library.Tracks.Where(t => q.Length == 0 || t.Title.ToLowerInvariant().Contains(q) || t.Artist.ToLowerInvariant().Contains(q) || t.Album.ToLowerInvariant().Contains(q)).ToList();
        LibPlaylists.ItemsSource = _library.Playlists.Where(p => q.Length == 0 || p.Path.ToLowerInvariant().Contains(q)).ToList();
    }

    private async void LibSide_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (ReferenceEquals(sender, LibSide)) await LoadLibraryAsync(); else ApplyLibraryFilter();
    }

    private void LibSearch_TextChanged(AutoSuggestBox sender, AutoSuggestBoxTextChangedEventArgs args) => ApplyLibraryFilter();
    private async void LibReload_Click(object sender, RoutedEventArgs e) => await LoadLibraryAsync();

    private async void LibPlaylists_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (LibPlaylists.SelectedItem is not PlaylistRow p || p.Kind == "folder") return;
        var body = p.Entries.Count == 0 ? "(empty)" : string.Join("\n", p.Entries.Select((t, i) => $"{i + 1}. {t}"));
        if (p.ReadOnlyReason != null) body = $"Read-only: {p.ReadOnlyReason}\n\n" + body;
        await new ContentDialog { Title = p.Path, Content = new ScrollViewer { Content = new TextBlock { Text = body, TextWrapping = TextWrapping.Wrap }, MaxHeight = 480 }, CloseButtonText = "Close", XamlRoot = Content.XamlRoot }.ShowAsync();
    }

    private async void LibXml_Click(object sender, RoutedEventArgs e)
    {
        var picker = new Windows.Storage.Pickers.FileSavePicker { SuggestedFileName = "rekordbox" };
        picker.FileTypeChoices.Add("rekordbox XML", new List<string> { ".xml" });
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        var file = await picker.PickSaveFileAsync();
        if (file != null) await Run("Exporting…", () => Bridge.CallAsync("xml_export", new JsonObject { ["from"] = LibSideValue, ["out"] = file.Path }));
    }

    // ---------------------------------------------------------------- sync

    private async Task PlanSyncAsync(string? initial)
    {
        if (initial != null) _initialWinner = initial;
        var args = new JsonObject();
        if (_initialWinner != null) { args["initial_cues"] = _initialWinner; args["initial_playlists"] = _initialWinner; }
        var cfg = await Run("Loading settings…", () => Bridge.CallAsync("config_get"), quiet: true);
        var r = await Run("Comparing rekordbox and djay…", () => Bridge.CallAsync("sync_plan", args));
        if (r == null) { SyncHeadline.Text = "Couldn't compare the libraries — check Home and Settings."; return; }
        var plan = r["plan"]!;
        var scan = r["scan"]!;
        _syncPlanId = plan["plan_id"]!.GetValue<string>();
        var direction = cfg?["direction"]?.GetValue<string>() ?? "both";

        _loadingSync = true;
        DirectionChoice.SelectedIndex = Math.Max(0, Array.IndexOf(DirectionValues, direction));
        MatchMeta.IsOn = cfg?["match_by_metadata"]?.GetValue<bool>() ?? true;
        _loadingSync = false;

        int N(JsonNode? n) => n?.GetValue<int>() ?? 0;
        string Stats(string k) { var x = scan[k]!; return $"{N(x["tracks"]):N0} tracks · {N(x["cues"]):N0} cues · {N(x["playlists"]):N0} playlists"; }
        RbVersion.Text = "Version " + (scan["rekordbox"]!["app_version"]?.ToString() ?? "unknown");
        DjVersion.Text = "Version " + (scan["djay"]!["app_version"]?.ToString() ?? "unknown");
        RbStats.Text = Stats("rekordbox");
        DjStats.Text = Stats("djay");

        var matched = scan["matched"]!.GetValue<int>();
        MatchedCount.Text = matched.ToString("N0");
        var names = new Dictionary<string, string> { ["existing_mapping"] = "from earlier syncs", ["exact_path"] = "by file location", ["content_hash"] = "by identical audio", ["metadata"] = "by title, artist and length", ["user_confirmed"] = "confirmed by you" };
        MatchedBy.Text = string.Join(" · ", (scan["matched_by"]?.AsObject() ?? new JsonObject())
            .OrderByDescending(kv => kv.Value!.GetValue<int>())
            .Select(kv => $"{kv.Value!.GetValue<int>():N0} {(names.TryGetValue(kv.Key, out var n) ? n : kv.Key)}"));
        SyncFound.Text = $"{N(scan["unmatched_rekordbox"]):N0} only in rekordbox · {N(scan["unmatched_djay"]):N0} only in djay · {N(scan["playlists_paired"])} playlists paired";
        var expl = scan["explanation"]?.ToString();
        SyncExplain.Message = expl ?? "";
        SyncExplain.IsOpen = !string.IsNullOrEmpty(expl);

        var sugg = (scan["suggestion_list"]?.AsArray() ?? new JsonArray()).Select(x => new LineItem
        {
            Id = x!["rekordbox"]!.GetValue<string>() + "|" + x["djay"]!.GetValue<string>(),
            Title = "rekordbox  " + x["rekordbox_label"],
            Detail = "djay       " + x["djay_label"] + (x["reason"]!.ToString().Contains("more than one") ? "   (several candidates)" : ""),
        }).ToList();
        SuggestList.ItemsSource = sugg;
        SuggestPanel.Visibility = sugg.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        SuggestTitle.Text = $"{sugg.Count} possible matches — select the ones that are the same recording";
        foreach (var it in sugg.Where(i => !i.Detail.EndsWith("(several candidates)"))) SuggestList.SelectedItems.Add(it);

        var samples = scan["sample_unmatched_rekordbox"]!.AsArray().Select(x => "rekordbox only: " + x)
            .Concat(scan["sample_unmatched_djay"]!.AsArray().Select(x => "djay only: " + x))
            .Concat(scan["rekordbox"]!["warnings"]!.AsArray().Select(x => "rekordbox: " + x))
            .Concat(scan["djay"]!["warnings"]!.AsArray().Select(x => "djay: " + x))
            .Concat(plan["notes"]!.AsArray().Select(x => "note: " + x));
        SyncSamples.Text = string.Join("\n", samples);

        var conflicts = plan["conflicts"]!.AsArray().Count;
        var firstSync = r["first_sync"]?.GetValue<bool>() == true;
        SyncInitial.Visibility = conflicts > 0 && firstSync && direction == "both" ? Visibility.Visible : Visibility.Collapsed;
        InitialText.Text = $"{conflicts} cues or playlists differ between the apps. Choose the app whose version is copied over for this first sync; after that only changes are copied.";

        var opsView = r["ops_view"]!.AsArray();
        var items = new List<LineItem>();
        foreach (var grp in opsView.GroupBy(o => o!["target"]!.ToString()))
        {
            items.Add(new LineItem { Title = grp.Key == "djay" ? $"Into djay Pro — {grp.Count():N0}" : $"Into rekordbox — {grp.Count():N0}" });
            foreach (var o in grp.Take(250)) items.Add(new LineItem { Title = "   " + o!["summary"], Detail = "   " + (o["reason"]?.GetValue<string>() ?? "") });
            if (grp.Count() > 250) items.Add(new LineItem { Title = $"   and {grp.Count() - 250:N0} more" });
        }
        if (conflicts > 0 && SyncInitial.Visibility != Visibility.Visible)
            items.Add(new LineItem { Title = $"{conflicts} conflicts", Detail = "Pick a version on the Conflicts page; everything else can sync now." });
        foreach (var b in plan["blocked"]!.AsArray().Concat(plan["held"]!.AsArray()).Take(100))
            items.Add(new LineItem { Title = $"Not written ({b!["target"]}): {b["summary"]}", Detail = b["reason"]?.GetValue<string>() ?? "" });
        SyncOps.ItemsSource = items;

        var ops = opsView.Count;
        SyncHeadline.Text = ops > 0 ? $"{ops:N0} changes ready" : matched == 0 ? "Nothing to sync yet" : "Everything is in sync";
        var targets = opsView.Select(o => o!["target"]!.ToString()).ToHashSet();
        string? blocker = null;
        if (targets.Contains("rekordbox") && _rbRunning) blocker = "Quit rekordbox first.";
        if (targets.Contains("djay") && _djRunning) blocker = "Quit djay Pro first.";
        ApplyBlocker.Text = blocker ?? "";
        RbWarn.Text = "rekordbox is open — quit it so it can receive changes";
        RbWarn.Visibility = _rbRunning && targets.Contains("rekordbox") ? Visibility.Visible : Visibility.Collapsed;
        DjWarn.Text = "djay Pro is open — quit it so it can receive changes";
        DjWarn.Visibility = _djRunning && targets.Contains("djay") ? Visibility.Visible : Visibility.Collapsed;
        ApplyButton.Content = ops == 0 ? "Remember as in sync" : $"Sync {ops:N0} changes";
        ApplyButton.Visibility = ops > 0 || matched > 0 ? Visibility.Visible : Visibility.Collapsed;
        ApplyButton.IsEnabled = blocker == null;
    }

    private async void Sync_Click(object sender, RoutedEventArgs e) => await PlanSyncAsync(null);

    private async void SyncDirection_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingSync || DirectionChoice.SelectedIndex < 0) return;
        await Run("Saving…", () => Bridge.CallAsync("config_set", new JsonObject { ["direction"] = DirectionValues[DirectionChoice.SelectedIndex] }));
        await PlanSyncAsync(null);
    }

    private async void MatchMeta_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSync) return;
        await Run("Saving…", () => Bridge.CallAsync("config_set", new JsonObject { ["match_by_metadata"] = MatchMeta.IsOn }));
        await PlanSyncAsync(null);
    }

    private void SuggestAll_Click(object sender, RoutedEventArgs e) => SuggestList.SelectAll();
    private void SuggestNone_Click(object sender, RoutedEventArgs e) => SuggestList.SelectedItems.Clear();

    private async void Pair_Click(object sender, RoutedEventArgs e)
    {
        var pairs = new JsonArray();
        foreach (var it in SuggestList.SelectedItems.OfType<LineItem>())
        {
            var parts = it.Id.Split('|', 2);
            pairs.Add(new JsonObject { ["rekordbox"] = parts[0], ["djay"] = parts[1] });
        }
        if (pairs.Count == 0) { await Alert("Select at least one pair first."); return; }
        await Run("Pairing tracks…", () => Bridge.CallAsync("pair_tracks", new JsonObject { ["pairs"] = pairs }));
        _library = null;
        await PlanSyncAsync(null);
    }

    private async void Diagnostics_Click(object sender, RoutedEventArgs e)
    {
        var r = await Run("Collecting diagnostics…", () => Bridge.CallAsync("diagnostics"));
        if (r?["text"]?.ToString() is not string text) return;
        var dp = new Windows.ApplicationModel.DataTransfer.DataPackage();
        dp.SetText(text);
        Windows.ApplicationModel.DataTransfer.Clipboard.SetContent(dp);
        DiagButton.Content = "Diagnostics copied";
    }
    private async void InitialRb_Click(object sender, RoutedEventArgs e) => await PlanSyncAsync("rekordbox");
    private async void InitialDj_Click(object sender, RoutedEventArgs e) => await PlanSyncAsync("djay");

    private async void Apply_Click(object sender, RoutedEventArgs e)
    {
        if (_syncPlanId == null) return;
        var r = await Run("Writing changes (with backup)…", () => Bridge.CallAsync("sync_apply", new JsonObject { ["plan_id"] = _syncPlanId }));
        if (r == null) return;
        var applied = r["applied"]!.AsArray().Count;
        var failed = r["failed"]!.AsArray();
        var sides = string.Join(" and ", r["sides_written"]!.AsArray().Select(s => s!.ToString()));
        Info(SyncInfo, failed.Count == 0 ? InfoBarSeverity.Success : InfoBarSeverity.Warning, failed.Count == 0 ? "Done" : "Some changes were not written",
            $"{applied} changes written{(sides.Length > 0 ? " to " + sides : "")}. " + string.Join(" ", failed.Select(f => f!.ToJsonString())));
        ApplyButton.Visibility = Visibility.Collapsed;
        _syncPlanId = null;
        _initialWinner = null;
        _library = null;
    }

    // ---------------------------------------------------------------- conflicts

    private async Task LoadConflictsAsync()
    {
        var c = await Run("Loading conflicts…", () => Bridge.CallAsync("conflicts"));
        ConflictList.ItemsSource = c?.AsArray().Select(x => new LineItem { Id = x!["conflict"]!["conflict_id"]!.GetValue<string>(), Title = x["conflict"]!["description"]!.GetValue<string>() }).ToList();
    }

    private async Task Resolve(string keep)
    {
        if (ConflictList.SelectedItem is not LineItem item) { await Alert("Select a conflict first."); return; }
        await Run("Resolving…", () => Bridge.CallAsync("resolve_conflict", new JsonObject { ["conflict_id"] = item.Id, ["keep"] = keep }));
        await LoadConflictsAsync();
    }

    private async void KeepRb_Click(object sender, RoutedEventArgs e) => await Resolve("rekordbox");
    private async void KeepDj_Click(object sender, RoutedEventArgs e) => await Resolve("djay");

    // ---------------------------------------------------------------- backups

    private async Task LoadBackupsAsync()
    {
        BackupList.ItemsSource = await Run("Loading backups…", () => Bridge.CallAsync<List<BackupEntry>>("backups"));
    }

    private void BackupShow_Click(object sender, RoutedEventArgs e)
    {
        if (BackupList.SelectedItem is BackupEntry b) System.Diagnostics.Process.Start("explorer.exe", $"\"{b.Dir}\"");
    }

    private async void BackupRestore_Click(object sender, RoutedEventArgs e)
    {
        if (BackupList.SelectedItem is not BackupEntry b) { await Alert("Select a backup first."); return; }
        var app = b.Side == "djay" ? "djay Pro" : "rekordbox";
        if (!await Confirm("Restore this backup?", $"The {app} library goes back to how it was at {b.Text.Split('·')[0].Trim()}. Quit {app} first. Your current files are saved before restoring.", "Restore")) return;
        if (await Run("Restoring…", () => Bridge.CallAsync("backup_restore", new JsonObject { ["side"] = b.Side, ["dir"] = b.Dir })) != null)
            await Alert("Restored.");
        await LoadBackupsAsync();
    }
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
