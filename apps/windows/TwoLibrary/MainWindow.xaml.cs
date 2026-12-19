using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace TwoLibrary;

public sealed partial class MainWindow : Window
{
    private bool _loadingSettings;
    private bool _loadingSync;
    private bool _quitting;
    private int _busyCount;
    private string _currentTag = "home";
    private string? _usbVolume;
    private UsbPlan? _usbPlan;
    private string? _syncPlanId;
    private JsonNode? _lastSyncResult;
    private bool? _rbRunning, _djRunning;
    private bool _perfLock;
    private DateTimeOffset _lastConfigChange = DateTimeOffset.MinValue;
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
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1000, 700));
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
        if (_perfLock && state != "locked" && (DateTimeOffset.UtcNow - _lastConfigChange).TotalSeconds < 2.0)
        {
            return;
        }
        ApplyStatusUi(state, s["message"]?.GetValue<string>() ?? "", s["rekordbox_running"], s["djay_running"]);
    }

    private void ApplyStatusUi(string state, string message, JsonNode? rbNode, JsonNode? djNode)
    {
        StateLabel.Text = Label(state);
        StateMessage.Text = message;
        StateIcon.Glyph = state switch { "ready" => "\uE73E", "pending" => "\uE895", "conflict" => "\uE7BA", "locked" => "\uE72E", _ => "\uE711" };
        if (rbNode != null) _rbRunning = rbNode.GetValue<bool>();
        if (djNode != null) _djRunning = djNode.GetValue<bool>();
        static string R(bool? b) => b.HasValue ? (b.Value ? "open" : "closed") : "unknown";
        AppsLabel.Text = $"rekordbox: {R(_rbRunning)}   ·   djay Pro: {R(_djRunning)}";
        RbState.Text = $"rekordbox is {R(_rbRunning)}";
        DjState.Text = $"djay Pro is {R(_djRunning)}";
    }

    public async Task RefreshAfterExternalConfigAsync()
    {
        var wasLocked = _perfLock;
        await LoadSettingsAsync();
        if (wasLocked && !_perfLock && (_currentTag is "sync" or "conflicts" || _syncPlanId != null))
        {
            await PlanSyncAsync();
        }
        else if (!_perfLock)
        {
            await RefreshStatusAsync();
        }
    }

    private async Task RefreshStatusAsync()
    {
        var st = await Run("Checking libraries…", () => Bridge.CallAsync("status"), quiet: true);
        if (st != null) ShowStatus(st);
    }

    public void ShowSection(string tag)
    {
        foreach (var item in Nav.MenuItems.OfType<NavigationViewItem>())
            if ((string)item.Tag == tag) Nav.SelectedItem = item;
    }

    private async void Nav_SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        var tag = (args.SelectedItem as NavigationViewItem)?.Tag as string ?? "home";
        _currentTag = tag;
        foreach (var (k, p) in _panels) p.Visibility = k == tag ? Visibility.Visible : Visibility.Collapsed;
        switch (tag)
        {
            case "libraries": if (_library == null) await LoadLibraryAsync(); break;
            case "sync": if (_syncPlanId == null && !_perfLock) await PlanSyncAsync(); break;
            case "conflicts":
                if (_lastSyncResult == null && !_perfLock) await PlanSyncAsync();
                RenderConflicts();
                break;
            case "backups": await LoadBackupsAsync(); break;
            case "settings": await LoadSettingsAsync(); break;
        }
    }

    // ---------------------------------------------------------------- helpers

    private void BeginBusy(string label)
    {
        _busyCount++;
        Busy.IsActive = true;
        BusyText.Text = label;
    }

    private void EndBusy()
    {
        _busyCount = Math.Max(0, _busyCount - 1);
        if (_busyCount == 0)
        {
            Busy.IsActive = false;
            BusyText.Text = "";
        }
    }

    private async Task<T?> Run<T>(string label, Func<Task<T?>> work, bool quiet = false)
    {
        if (!quiet) BeginBusy(label);
        try { return await work(); }
        catch (Exception ex)
        {
            if (!quiet) await Alert(ex.Message);
            return default;
        }
        finally { if (!quiet) EndBusy(); }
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

    private static void Info(InfoBar bar, InfoBarSeverity sev, string title, string message)
    {
        bar.Severity = sev;
        bar.Title = title;
        bar.Message = message;
        bar.IsOpen = true;
    }

    private static void SelectTag(ComboBox box, string tag)
    {
        var found = box.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string?)i.Tag == tag);
        if (found != null) box.SelectedItem = found;
    }

    private static string SelectedTag(ComboBox box, string fallback) =>
        (box.SelectedItem as ComboBoxItem)?.Tag as string ?? fallback;

    private static bool IsPermanentLimit(JsonNode? blocked)
    {
        if (blocked == null) return false;
        var target = blocked["target"]?.GetValue<string>() ?? "";
        var missing = blocked["missing"]?.AsArray();
        if (missing == null || missing.Count == 0) return false;
        if (target == "djay")
            return missing.All(m => m?.GetValue<string>() == "WriteMemoryCues");
        return missing.All(m => m?.GetValue<string>() is "CreatePlaylist" or "CreateFolder" or "DeletePlaylist" or "MovePlaylist");
    }

    private void UpdateLockUi(bool locked)
    {
        _perfLock = locked;
        SyncLockBar.IsOpen = locked;
        ConflictsLockBar.IsOpen = locked;
        CompareButton.IsEnabled = !locked;
        if (locked)
        {
            ApplyButton.IsEnabled = false;
            ApplyStatusUi("locked", "Performance Lock is on — pausing scans and writes", null, null);
        }
    }

    // ---------------------------------------------------------------- home / settings

    private async Task LoadSettingsAsync()
    {
        var cfg = await Run("Loading settings…", () => Bridge.CallAsync("config_get"), quiet: true);
        if (cfg == null) return;
        ApplyConfigToUi(cfg);
    }

    private void ApplyConfigToUi(JsonNode cfg)
    {
        _loadingSettings = true;
        _loadingSync = true;
        try
        {
            var rb = cfg["rekordbox_db"]?.GetValue<string>() ?? "No rekordbox library found in the usual place.";
            var dj = cfg["djay_db"]?.GetValue<string>() ?? "No djay library found in the usual place.";
            RbPath.Text = rb;
            DjPath.Text = dj;
            SettingsRbPath.Text = rb;
            SettingsDjPath.Text = dj;

            var autoSync = cfg["auto_sync"]?.GetValue<bool>() ?? false;
            var perfLock = cfg["performance_lock"]?.GetValue<bool>() ?? false;
            AutoSync.IsOn = autoSync;
            PerfLock.IsOn = perfLock;
            HeaderPerfLock.IsOn = perfLock;
            AtLogin.IsOn = cfg["start_at_login"]?.GetValue<bool>() ?? false;

            var cueDir = cfg["direction"]?.GetValue<string>() ?? "both";
            var plDir = cfg["playlist_direction"]?.GetValue<string>() ?? cueDir;
            var initCues = cfg["initial_cues"]?.GetValue<string>() ?? "ask";
            var initPl = cfg["initial_playlists"]?.GetValue<string>() ?? (cfg["merge_playlists"]?.GetValue<bool>() == true ? "merge" : "ask");

            SelectTag(CueDirectionBox, cueDir);
            SelectTag(PlaylistDirectionBox, plDir);
            SelectTag(FirstSyncCuesBox, initCues);
            SelectTag(FirstSyncPlaylistsBox, initPl);
            UpdateDirectionVisibility(cueDir, plDir);
            MatchMeta.IsOn = cfg["match_by_metadata"]?.GetValue<bool>() ?? true;

            UpdateLockUi(perfLock);
            (Application.Current as App)?.UpdateTrayToggles(autoSync, perfLock);
        }
        finally
        {
            _loadingSettings = false;
            _loadingSync = false;
        }
    }

    private void UpdateDirectionVisibility(string cueDir, string plDir)
    {
        FirstSyncCuesBox.Visibility = cueDir == "both" ? Visibility.Visible : Visibility.Collapsed;
        FirstSyncPlaylistsBox.Visibility = plDir == "both" ? Visibility.Visible : Visibility.Collapsed;
        FirstSyncPanel.Visibility = cueDir == "both" || plDir == "both" ? Visibility.Visible : Visibility.Collapsed;
        var oneWay = cueDir is "rekordbox_to_djay" or "djay_to_rekordbox" || plDir is "rekordbox_to_djay" or "djay_to_rekordbox";
        OneWayNote.Visibility = oneWay ? Visibility.Visible : Visibility.Collapsed;
    }

    private async Task SaveConfigPatchAsync(JsonObject patch, bool refreshStatus = true)
    {
        var wasLocked = _perfLock;
        var cfg = await Run("Saving…", () => Bridge.CallAsync("config_set", patch));
        if (cfg == null) return;
        _lastConfigChange = DateTimeOffset.UtcNow;
        ApplyConfigToUi(cfg);
        if (patch.ContainsKey("start_at_login"))
            StartupRegistration.Apply(AtLogin.IsOn);
        if (_perfLock) return;
        var unlocked = wasLocked && !_perfLock;
        if (unlocked && (_currentTag is "sync" or "conflicts" || _syncPlanId != null))
        {
            await PlanSyncAsync();
        }
        else if (refreshStatus)
        {
            await RefreshStatusAsync();
        }
    }

    private async Task ChooseLibrary(string key, string ext)
    {
        var picker = new Windows.Storage.Pickers.FileOpenPicker();
        picker.FileTypeFilter.Add(ext);
        WinRT.Interop.InitializeWithWindow.Initialize(picker, WinRT.Interop.WindowNative.GetWindowHandle(this));
        var file = await picker.PickSingleFileAsync();
        if (file == null) return;
        _library = null;
        _syncPlanId = null;
        _lastSyncResult = null;
        await SaveConfigPatchAsync(new JsonObject { [key] = file.Path });
    }

    private async void ChooseRekordbox_Click(object sender, RoutedEventArgs e) => await ChooseLibrary("rekordbox_db", ".db");
    private async void ChooseDjay_Click(object sender, RoutedEventArgs e) => await ChooseLibrary("djay_db", ".db");
    private void ShowUsb_Click(object sender, RoutedEventArgs e) => ShowSection("usb");
    private void GoSync_Click(object sender, RoutedEventArgs e) => ShowSection("sync");
    private void GoConflicts_Click(object sender, RoutedEventArgs e) => ShowSection("conflicts");

    public async void SwitchTo(string side)
    {
        var target = side == "djay" ? "djay Pro" : "rekordbox";
        await Run($"Switching to {target}…", () => Bridge.CallAsync("switch", new JsonObject { ["to"] = side, ["timeout_secs"] = 900, ["launch"] = true }));
        await RefreshStatusAsync();
        if (_currentTag == "sync" || _syncPlanId != null) await PlanSyncAsync();
    }

    private void OpenRekordbox_Click(object sender, RoutedEventArgs e) => SwitchTo("rekordbox");
    private void OpenDjay_Click(object sender, RoutedEventArgs e) => SwitchTo("djay");

    private async void Setting_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSettings) return;
        await SaveConfigPatchAsync(new JsonObject
        {
            ["auto_sync"] = AutoSync.IsOn,
            ["performance_lock"] = PerfLock.IsOn,
            ["start_at_login"] = AtLogin.IsOn,
        });
    }

    private async void HeaderPerfLock_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSettings) return;
        await SaveConfigPatchAsync(new JsonObject { ["performance_lock"] = HeaderPerfLock.IsOn });
    }

    private async void Unlock_Click(object sender, RoutedEventArgs e)
    {
        await SaveConfigPatchAsync(new JsonObject { ["performance_lock"] = false });
    }

    private async void SaveKeys_Click(object sender, RoutedEventArgs e)
    {
        if (RbKey.Password.Length > 0) Secrets.Set("rekordbox", RbKey.Password);
        if (OlKey.Password.Length > 0) Secrets.Set("onelibrary", OlKey.Password);
        RbKey.Password = OlKey.Password = "";
        await Bridge.RestartAgentAsync();
        await RefreshStatusAsync();
    }

    private async void ForgetKeys_Click(object sender, RoutedEventArgs e)
    {
        Secrets.Forget();
        await Bridge.RestartAgentAsync();
        await RefreshStatusAsync();
    }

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
        BeginBusy("Reading the stick…");
        try
        {
            var plan = await Bridge.CallAsync<UsbPlan>("usb_plan", new JsonObject { ["volume"] = _usbVolume, ["options"] = UsbOptions() });
            ShowPlan(plan, null);
        }
        catch (Exception ex) { ShowPlan(null, ex.Message); }
        finally { EndBusy(); }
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
        BeginBusy($"Reading {(side == "djay" ? "djay Pro" : "rekordbox")}…");
        try
        {
            _library = await Bridge.CallAsync<LibraryData>("library_browse", new JsonObject { ["side"] = side });
            LibHeader.Text = $"{_library!.App} {_library.AppVersion} — {_library.Tracks.Count:N0} tracks · {_library.Tracks.Count(t => t.Matched):N0} in both apps · {_library.Playlists.Count:N0} playlists";
            LibStatus.Text = _library.DbPath;
        }
        catch (Exception ex)
        {
            _library = null;
            LibHeader.Text = "Can't read this library";
            LibStatus.Text = ex.Message;
        }
        finally { EndBusy(); }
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

    private async Task PlanSyncAsync(bool keepInfo = false)
    {
        if (_perfLock)
        {
            UpdateLockUi(true);
            return;
        }
        if (!keepInfo) SyncInfo.IsOpen = false;
        var cfg = await Run("Loading settings…", () => Bridge.CallAsync("config_get"), quiet: true);
        if (cfg != null) ApplyConfigToUi(cfg);
        if (_perfLock) return;

        var r = await Run("Comparing rekordbox and djay…", () => Bridge.CallAsync("sync_plan", new JsonObject()));
        if (r == null)
        {
            SyncHeadline.Text = "Couldn't compare the libraries — check Home and Settings.";
            return;
        }
        _lastSyncResult = r;
        RenderSyncPlan(r);
        RenderConflicts();
    }

    private void RenderSyncPlan(JsonNode r)
    {
        var plan = r["plan"]!;
        var scan = r["scan"]!;
        _syncPlanId = plan["plan_id"]!.GetValue<string>();

        if (r["rekordbox_running"] is JsonNode rbRun) _rbRunning = rbRun.GetValue<bool>();
        if (r["djay_running"] is JsonNode djRun) _djRunning = djRun.GetValue<bool>();

        static int N(JsonNode? n) => n?.GetValue<int>() ?? 0;
        string Stats(string k) { var x = scan[k]!; return $"{N(x["tracks"]):N0} tracks · {N(x["cues"]):N0} cues · {N(x["playlists"]):N0} playlists"; }
        RbVersion.Text = scan["rekordbox"]!["app_version"] is JsonNode rv ? "Version " + rv : "";
        DjVersion.Text = scan["djay"]!["app_version"] is JsonNode dv ? "Version " + dv : "";
        RbStats.Text = Stats("rekordbox");
        DjStats.Text = Stats("djay");

        var unlisted = N(scan["djay"]!["unlisted"]);
        var incomplete = N(scan["djay"]!["incomplete_playlists"]);
        if (unlisted > 0)
        {
            DjUnlisted.Visibility = Visibility.Visible;
            DjUnlisted.Text = $"{unlisted:N0} {(unlisted == 1 ? "playlist" : "playlists")} saved earlier {(unlisted == 1 ? "is" : "are")} not linked in djay's sidebar yet";
        }
        else if (incomplete > 0)
        {
            DjUnlisted.Visibility = Visibility.Visible;
            DjUnlisted.Text = $"{incomplete:N0} {(incomplete == 1 ? "playlist needs" : "playlists need")} track links updated in djay Pro";
        }
        else
        {
            DjUnlisted.Visibility = Visibility.Collapsed;
        }

        var matched = N(scan["matched"]);
        MatchedCount.Text = matched.ToString("N0");
        var names = new Dictionary<string, string>
        {
            ["existing_mapping"] = "from earlier syncs",
            ["exact_path"] = "by file location",
            ["content_hash"] = "by identical audio",
            ["metadata"] = "by title, artist and length",
            ["user_confirmed"] = "confirmed by you",
        };
        MatchedBy.Text = string.Join(" · ", (scan["matched_by"]?.AsObject() ?? new JsonObject())
            .OrderByDescending(kv => kv.Value!.GetValue<int>())
            .Select(kv => $"{kv.Value!.GetValue<int>():N0} {(names.TryGetValue(kv.Key, out var nm) ? nm : kv.Key)}"));
        SyncFound.Text = $"{N(scan["unmatched_rekordbox"]):N0} only in rekordbox · {N(scan["unmatched_djay"]):N0} only in djay · {N(scan["playlists_paired"]):N0} playlists paired";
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
        MatchingExpander.Header = sugg.Count == 0 ? "Matching options" : $"Matching options · {sugg.Count} possible matches to check";
        if (matched == 0) MatchingExpander.IsExpanded = true;
        foreach (var it in sugg.Where(i => !i.Detail.EndsWith("(several candidates)"))) SuggestList.SelectedItems.Add(it);

        var samples = scan["sample_unmatched_rekordbox"]!.AsArray().Select(x => "rekordbox only: " + x)
            .Concat(scan["sample_unmatched_djay"]!.AsArray().Select(x => "djay only: " + x))
            .Concat(scan["rekordbox"]!["warnings"]!.AsArray().Select(x => "rekordbox: " + x))
            .Concat(scan["djay"]!["warnings"]!.AsArray().Select(x => "djay: " + x))
            .Concat(plan["notes"]!.AsArray().Select(x => "note: " + x));
        SyncSamples.Text = string.Join("\n", samples);

        var conflictsArr = plan["conflicts"]!.AsArray();
        var conflicts = conflictsArr.Count;
        var opsView = r["ops_view"]!.AsArray();
        var repairs = opsView.Count(o => o?["repair"]?.GetValue<bool>() == true || o?["kind"]?.GetValue<string>() == "repair");

        if (repairs > 0)
        {
            var word = repairs == 1 ? "playlist" : "playlists";
            Info(SyncRepairBar, InfoBarSeverity.Informational,
                $"Reconnect {repairs:N0} {word} in djay Pro",
                $"An earlier TwoLibrary sync saved {(repairs == 1 ? "this playlist" : "these playlists")} to djay's database without all of djay's browser or track links. Pressing Sync reconnects {(repairs == 1 ? "it" : "them")} in place without duplicating anything.");
        }
        else
        {
            SyncRepairBar.IsOpen = false;
        }

        SyncConflictsCard.Visibility = conflicts > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (conflicts > 0)
        {
            SyncConflictsHeader.Text = $"{conflicts:N0} need your decision";
            SyncConflictsText.Text = "Pick a default winner in What to sync above, or decide each one on the Conflicts page. Everything else can sync right now.";
        }

        var items = new List<LineItem>();
        foreach (var target in new[] { "djay", "rekordbox" })
        {
            var grp = opsView.Where(o => o?["target"]?.GetValue<string>() == target).ToList();
            if (grp.Count == 0) continue;
            var imports = grp.Count(o => o?["kind"]?.GetValue<string>() == "import");
            var links = grp.Count(o => o?["kind"]?.GetValue<string>() == "materialize");
            var grpRepairs = grp.Count(o => o?["repair"]?.GetValue<bool>() == true || o?["kind"]?.GetValue<string>() == "repair");
            var grpCues = grp.Count(o => o?["domain"]?.GetValue<string>() == "cues");
            var grpLists = grp.Count - imports - links - grpRepairs - grpCues;
            var parts = new List<string>();
            if (imports > 0) parts.Add($"{imports:N0} {(imports == 1 ? "track" : "tracks")} to import");
            if (links > 0) parts.Add($"{links:N0} {(links == 1 ? "track" : "tracks")} to link");
            if (grpRepairs > 0) parts.Add($"{grpRepairs:N0} {(grpRepairs == 1 ? "playlist" : "playlists")} to reconnect");
            if (grpLists > 0) parts.Add($"{grpLists:N0} playlist {(grpLists == 1 ? "change" : "changes")}");
            if (grpCues > 0) parts.Add($"{grpCues:N0} {(grpCues == 1 ? "track" : "tracks")} with cue changes");
            var detail = parts.Count > 0 ? string.Join(" · ", parts) : $"{grp.Count:N0}";
            items.Add(new LineItem { Title = target == "djay" ? $"Into djay Pro — {detail}" : $"Into rekordbox — {detail}" });
            foreach (var o in grp.Take(250))
                items.Add(new LineItem { Title = "   " + o!["summary"]?.GetValue<string>(), Detail = "   " + (o["reason"]?.GetValue<string>() ?? "") });
            if (grp.Count > 250) items.Add(new LineItem { Title = $"   and {grp.Count - 250:N0} more" });
        }
        SyncOps.ItemsSource = items;

        var heldCount = plan["held"]!.AsArray().Count;
        SyncHeldNote.Visibility = heldCount > 0 ? Visibility.Visible : Visibility.Collapsed;
        SyncHeldNote.Text = $"{heldCount:N0} changes are kept one-way based on What to sync.";

        var allBlocked = plan["blocked"]!.AsArray();
        var issues = allBlocked.Where(b => !IsPermanentLimit(b)).ToList();
        var limits = allBlocked.Where(IsPermanentLimit).ToList();
        var indexProblem = scan["djay"]!["index_problem"]?.GetValue<string>();
        var hasIssues = issues.Count > 0 || !string.IsNullOrEmpty(indexProblem);

        SyncBlockedCard.Visibility = issues.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (issues.Count > 0)
        {
            SyncBlockedHeader.Text = $"Needs attention ({issues.Count:N0})";
            SyncBlockedList.ItemsSource = issues
                .GroupBy(b => b!["reason"]?.GetValue<string>() ?? "")
                .OrderByDescending(g => g.Count())
                .Select(g => new LineItem
                {
                    Title = $"{g.Key} ({g.Count():N0})",
                    Detail = string.Join(" · ", g.Take(5).Select(b => b!["summary"]?.GetValue<string>() ?? "")),
                }).ToList();
        }

        SyncLimitsExpander.Visibility = limits.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (limits.Count > 0)
        {
            SyncLimitsExpander.Header = $"Not supported by the other app ({limits.Count:N0})";
            SyncLimitsList.ItemsSource = limits
                .GroupBy(b => b!["reason"]?.GetValue<string>() ?? "")
                .OrderByDescending(g => g.Count())
                .Select(g => new LineItem
                {
                    Title = $"{g.Key} ({g.Count():N0})",
                    Detail = string.Join(" · ", g.Take(5).Select(b => b!["summary"]?.GetValue<string>() ?? "")),
                }).ToList();
        }

        var cueDir = r["direction"]?.GetValue<string>() ?? SelectedTag(CueDirectionBox, "both");
        var plDir = r["playlist_direction"]?.GetValue<string>() ?? SelectedTag(PlaylistDirectionBox, cueDir);
        var bothOff = cueDir == "off" && plDir == "off";
        var ops = opsView.Count;
        var settled = ops == 0 && conflicts == 0 && !hasIssues && !bothOff && matched > 0;

        SyncHeadline.Text =
            ops > 0
                ? (repairs == ops ? $"{repairs:N0} {(repairs == 1 ? "playlist" : "playlists")} ready to reconnect" : $"{ops:N0} {(ops == 1 ? "change" : "changes")} ready")
            : bothOff ? "Sync is turned off"
            : conflicts > 0 ? "Waiting for your decisions"
            : hasIssues ? "Nothing ready to write"
            : matched == 0 ? "Nothing to sync yet"
            : "Everything is in sync";

        SyncEmptyText.Visibility = ops == 0 ? Visibility.Visible : Visibility.Collapsed;
        if (ops == 0)
        {
            SyncEmptyText.Text =
                bothOff ? "Both Cues and Playlists are set to Off above. Pick a direction to compare and sync."
                : conflicts > 0 ? "Decide the differences above; what they lead to appears here."
                : hasIssues ? (indexProblem ?? "See Needs attention below for why these items could not be planned.")
                : matched == 0 ? "No track is in both apps yet, so there is nothing to copy."
                : "Everything enabled is in sync.";
        }

        var targets = opsView.Select(o => o!["target"]!.GetValue<string>()).ToHashSet();
        var rbRunNow = _rbRunning == true;
        var djRunNow = _djRunning == true;
        string? blocker = null;
        if (_perfLock) blocker = "Turn off Performance Lock first.";
        else if (targets.Contains("rekordbox") && rbRunNow && targets.Contains("djay") && djRunNow) blocker = "Quit rekordbox and djay Pro first.";
        else if (targets.Contains("rekordbox") && rbRunNow) blocker = "Quit rekordbox first.";
        else if (targets.Contains("djay") && djRunNow) blocker = "Quit djay Pro first.";

        ApplyBlocker.Text = blocker ?? "";
        RbWarn.Text = "rekordbox is open — quit it so it can receive changes";
        RbWarn.Visibility = rbRunNow && targets.Contains("rekordbox") ? Visibility.Visible : Visibility.Collapsed;
        DjWarn.Text = "djay Pro is open — quit it so it can receive changes";
        DjWarn.Visibility = djRunNow && targets.Contains("djay") ? Visibility.Visible : Visibility.Collapsed;

        var firstSync = r["first_sync"]?.GetValue<bool>() == true;
        MarkSyncedButton.Visibility = ops == 0 && settled && firstSync ? Visibility.Visible : Visibility.Collapsed;
        ApplyButton.Content = ops == 0
            ? "Sync"
            : (repairs == ops ? $"Reconnect {repairs:N0} {(repairs == 1 ? "playlist" : "playlists")}" : $"Sync {ops:N0} {(ops == 1 ? "change" : "changes")}");
        ApplyButton.IsEnabled = ops > 0 && blocker == null;

        // Reflect into status bar so Home and Sync never disagree.
        if (conflicts > 0)
            ApplyStatusUi("conflict", $"{conflicts} {(conflicts == 1 ? "conflict needs" : "conflicts need")} your decision", r["rekordbox_running"], r["djay_running"]);
        else if (ops > 0)
            ApplyStatusUi("pending", blocker != null ? $"{ops} changes ready — {blocker}" : $"{ops} {(ops == 1 ? "change" : "changes")} ready to sync", r["rekordbox_running"], r["djay_running"]);
        else if (hasIssues)
            ApplyStatusUi("blocked", indexProblem ?? $"{issues.Count} items could not be planned — see Sync", r["rekordbox_running"], r["djay_running"]);
        else
            ApplyStatusUi("ready", "Libraries are in sync", r["rekordbox_running"], r["djay_running"]);
    }

    private async void Sync_Click(object sender, RoutedEventArgs e) => await PlanSyncAsync();

    private async void SyncSetting_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loadingSync) return;
        var cueDir = SelectedTag(CueDirectionBox, "both");
        var plDir = SelectedTag(PlaylistDirectionBox, cueDir);
        var initCues = SelectedTag(FirstSyncCuesBox, "ask");
        var initPl = SelectedTag(FirstSyncPlaylistsBox, "ask");
        UpdateDirectionVisibility(cueDir, plDir);

        var patch = new JsonObject
        {
            ["direction"] = cueDir,
            ["playlist_direction"] = plDir,
            ["initial_cues"] = initCues == "ask" ? null : initCues,
            ["initial_playlists"] = initPl is "rekordbox" or "djay" ? initPl : null,
            ["merge_playlists"] = initPl == "merge",
        };
        await SaveConfigPatchAsync(patch, refreshStatus: false);
        await PlanSyncAsync();
    }

    private async void MatchMeta_Toggled(object sender, RoutedEventArgs e)
    {
        if (_loadingSync) return;
        await SaveConfigPatchAsync(new JsonObject { ["match_by_metadata"] = MatchMeta.IsOn }, refreshStatus: false);
        await PlanSyncAsync();
    }

    private async void ResetDecisions_Click(object sender, RoutedEventArgs e)
    {
        if (await Run("Resetting saved decisions…", () => Bridge.CallAsync("reset_decisions")) != null)
            await PlanSyncAsync();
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
        await PlanSyncAsync();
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

    private async void Apply_Click(object sender, RoutedEventArgs e)
    {
        if (_syncPlanId == null) return;
        BeginBusy("Writing changes (with backup)…");
        try
        {
            var r = await Bridge.CallAsync("sync_apply", new JsonObject { ["plan_id"] = _syncPlanId });
            if (r == null) return;
            var applied = r["applied"]!.AsArray().Count;
            var failed = r["failed"]!.AsArray();
            var sides = string.Join(" and ", r["sides_written"]!.AsArray().Select(s => s!.ToString() == "djay" ? "djay Pro" : s!.ToString()));
            var failGroups = failed
                .Select(f => f!.AsArray())
                .GroupBy(a => a.Count > 1 ? string.Join(": ", a.Skip(1).Select(x => x?.ToString())) : (a.FirstOrDefault()?.ToString() ?? ""))
                .Select(g => g.Count() == 1 ? g.Key : $"{g.Key} ({g.Count():N0} changes)");
            var msg = $"{applied:N0} {(applied == 1 ? "change" : "changes")} written{(sides.Length > 0 ? " to " + sides : "")}."
                + (failed.Count > 0 ? " " + string.Join("; ", failGroups) : "");
            Info(SyncInfo, failed.Count == 0 ? InfoBarSeverity.Success : InfoBarSeverity.Warning,
                failed.Count == 0 ? "Sync complete" : "Some changes were not written", msg);
            _library = null;
            await PlanSyncAsync(keepInfo: true);
        }
        catch (Exception ex)
        {
            await Alert(ex.Message);
            if (ex.Message.Contains("changed after this preview") || ex.Message.Contains("Quit "))
                await PlanSyncAsync();
        }
        finally
        {
            EndBusy();
        }
    }

    // ---------------------------------------------------------------- conflicts

    private List<LineItem> CurrentConflictItems()
    {
        var arr = _lastSyncResult?["plan"]?["conflicts"]?.AsArray();
        if (arr == null) return new();
        return arr.Select(c =>
        {
            var label = c!["label"]?.GetValue<string>();
            var desc = c["description"]?.GetValue<string>() ?? "";
            var rb = c["rekordbox_text"]?.GetValue<string>() ?? "—";
            var dj = c["djay_text"]?.GetValue<string>() ?? "—";
            return new LineItem
            {
                Id = c["conflict_id"]!.GetValue<string>(),
                Title = !string.IsNullOrEmpty(label) ? label : desc,
                Detail = $"rekordbox: {rb}   |   djay Pro: {dj}",
            };
        }).ToList();
    }

    private void RenderConflicts()
    {
        var items = CurrentConflictItems();
        ConflictList.ItemsSource = items;
        var has = items.Count > 0;
        ConflictEmptyText.Visibility = has ? Visibility.Collapsed : Visibility.Visible;
        KeepRbButton.IsEnabled = has && !_perfLock;
        KeepDjButton.IsEnabled = has && !_perfLock;
        AllRbButton.IsEnabled = has && !_perfLock;
        AllDjButton.IsEnabled = has && !_perfLock;
    }

    private async void RefreshConflicts_Click(object sender, RoutedEventArgs e) => await PlanSyncAsync();

    private async Task ResolveOne(string keep)
    {
        if (ConflictList.SelectedItem is not LineItem item) { await Alert("Select a conflict first."); return; }
        var choices = new JsonArray { new JsonObject { ["conflict_id"] = item.Id, ["keep"] = keep } };
        if (await Run("Saving decision…", () => Bridge.CallAsync("resolve_conflicts", new JsonObject { ["choices"] = choices })) != null)
            await PlanSyncAsync();
    }

    private async Task ResolveAll(string keep)
    {
        var items = CurrentConflictItems();
        if (items.Count == 0) return;
        var choices = new JsonArray();
        foreach (var it in items)
            choices.Add(new JsonObject { ["conflict_id"] = it.Id, ["keep"] = keep });
        if (await Run($"Saving {items.Count:N0} decisions…", () => Bridge.CallAsync("resolve_conflicts", new JsonObject { ["choices"] = choices })) != null)
            await PlanSyncAsync();
    }

    private async void KeepRb_Click(object sender, RoutedEventArgs e) => await ResolveOne("rekordbox");
    private async void KeepDj_Click(object sender, RoutedEventArgs e) => await ResolveOne("djay");
    private async void AllRb_Click(object sender, RoutedEventArgs e) => await ResolveAll("rekordbox");
    private async void AllDj_Click(object sender, RoutedEventArgs e) => await ResolveAll("djay");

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
        {
            _library = null;
            _syncPlanId = null;
            await Alert("Restored.");
        }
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
