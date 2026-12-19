using System.Text.Json.Nodes;
using H.NotifyIcon;
using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace TwoLibrary;

public partial class App : Application
{
    private MainWindow? _window;
    private TaskbarIcon? _tray;
    private MenuFlyoutItem? _trayStatus;
    private ToggleMenuFlyoutItem? _trayAutoSync;
    private ToggleMenuFlyoutItem? _trayPerfLock;

    public static string CrashLogPath
    {
        get
        {
            var home = Environment.GetEnvironmentVariable("TWOLIBRARY_HOME");
            var dir = string.IsNullOrEmpty(home)
                ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "TwoLibrary")
                : home;
            return Path.Combine(dir, "logs", "app-errors.log");
        }
    }

    public static void LogError(string where, Exception ex)
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(CrashLogPath)!);
            File.AppendAllText(CrashLogPath, $"[{DateTime.Now:O}] {where}: {ex}\n\n");
        }
        catch { }
    }

    public App()
    {
        AppDomain.CurrentDomain.UnhandledException += (s, e) => { if (e.ExceptionObject is Exception ex) LogError("unhandled", ex); };
        TaskScheduler.UnobservedTaskException += (s, e) => { LogError("task", e.Exception); e.SetObserved(); };
        UnhandledException += (s, e) => LogError("xaml", e.Exception);
        InitializeComponent();
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        try
        {
            Launch();
        }
        catch (Exception ex)
        {
            LogError("launch", ex);
            throw;
        }
    }

    private void Launch()
    {
        _window = new MainWindow();
        _tray = BuildTray();
        _tray.ForceCreate();
        _window.Activate();
        _ = SyncTrayConfigAsync();
        Bridge.StartAgent(status => _window.DispatcherQueue.TryEnqueue(() => OnStatus(status)));
    }

    private async Task SyncTrayConfigAsync()
    {
        try
        {
            var cfg = await Bridge.CallAsync("config_get");
            if (cfg == null || _window == null) return;
            _window.DispatcherQueue.TryEnqueue(() =>
            {
                if (_trayAutoSync != null) _trayAutoSync.IsChecked = cfg["auto_sync"]?.GetValue<bool>() == true;
                if (_trayPerfLock != null) _trayPerfLock.IsChecked = cfg["performance_lock"]?.GetValue<bool>() == true;
            });
        }
        catch { }
    }

    public void UpdateTrayToggles(bool autoSync, bool perfLock)
    {
        if (_trayAutoSync != null) _trayAutoSync.IsChecked = autoSync;
        if (_trayPerfLock != null) _trayPerfLock.IsChecked = perfLock;
    }

    private static MenuFlyoutItem Item(string text, RoutedEventHandler onClick)
    {
        var i = new MenuFlyoutItem { Text = text };
        i.Click += onClick;
        return i;
    }

    private TaskbarIcon BuildTray()
    {
        _trayStatus = new MenuFlyoutItem { Text = "Starting…", IsEnabled = false };
        _trayAutoSync = new ToggleMenuFlyoutItem { Text = "Sync automatically" };
        _trayAutoSync.Click += async (s, e) =>
        {
            if (_trayAutoSync == null) return;
            var on = _trayAutoSync.IsChecked;
            try
            {
                await Bridge.CallAsync("config_set", new JsonObject { ["auto_sync"] = on });
                if (_window != null) _ = _window.RefreshAfterExternalConfigAsync();
            }
            catch { }
        };
        _trayPerfLock = new ToggleMenuFlyoutItem { Text = "Performance Lock" };
        _trayPerfLock.Click += async (s, e) =>
        {
            if (_trayPerfLock == null) return;
            var on = _trayPerfLock.IsChecked;
            try
            {
                await Bridge.CallAsync("config_set", new JsonObject { ["performance_lock"] = on });
                if (_window != null) _ = _window.RefreshAfterExternalConfigAsync();
            }
            catch { }
        };
        var menu = new MenuFlyout();
        foreach (var x in new MenuFlyoutItemBase[]
        {
            _trayStatus,
            new MenuFlyoutSeparator(),
            Item("Open TwoLibrary…", (s, e) => { _window?.AppWindow.Show(); _window?.Activate(); }),
            Item("Sync rekordbox ⇄ djay…", (s, e) => { _window?.ShowSection("sync"); _window?.AppWindow.Show(); _window?.Activate(); }),
            Item("Convert USB stick…", (s, e) => { _window?.ShowSection("usb"); _window?.AppWindow.Show(); _window?.Activate(); }),
            new MenuFlyoutSeparator(),
            Item("Open rekordbox", (s, e) => _window?.SwitchTo("rekordbox")),
            Item("Open djay Pro", (s, e) => _window?.SwitchTo("djay")),
            new MenuFlyoutSeparator(),
            _trayAutoSync,
            _trayPerfLock,
            new MenuFlyoutSeparator(),
            Item("Quit TwoLibrary", (s, e) => Quit()),
        })
        {
            menu.Items.Add(x);
        }
        return new TaskbarIcon
        {
            ToolTipText = "TwoLibrary",
            NoLeftClickDelay = true,
            ContextMenuMode = ContextMenuMode.SecondWindow,
            ContextFlyout = menu,
            IconSource = new GeneratedIconSource
            {
                Text = "2L",
                FontSize = 36,
                Foreground = new SolidColorBrush(Colors.White),
                Background = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 58, 58, 58)),
            },
        };
    }

    private void OnStatus(JsonNode status)
    {
        _window?.ShowStatus(status);
        var state = status["state"]?.GetValue<string>() ?? "blocked";
        var msg = status["message"]?.GetValue<string>() ?? "";
        if (_trayStatus != null) _trayStatus.Text = $"{MainWindow.Label(state)} — {msg}";
        if (_tray != null) _tray.ToolTipText = $"TwoLibrary: {MainWindow.Label(state)}";
        if (_trayPerfLock != null) _trayPerfLock.IsChecked = state == "locked";
    }

    private void Quit()
    {
        Bridge.StopAgent();
        _tray?.Dispose();
        _window?.Shutdown();
        Exit();
    }
}
