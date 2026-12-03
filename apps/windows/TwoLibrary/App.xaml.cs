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
        Bridge.StartAgent(status => _window.DispatcherQueue.TryEnqueue(() => OnStatus(status)));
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
        var pause = new ToggleMenuFlyoutItem { Text = "Pause automatic sync" };
        pause.Click += async (s, e) => await Bridge.CallAsync("config_set", new JsonObject { ["auto_sync"] = !pause.IsChecked });
        var perfLock = new ToggleMenuFlyoutItem { Text = "Performance Lock" };
        perfLock.Click += async (s, e) => await Bridge.CallAsync("config_set", new JsonObject { ["performance_lock"] = perfLock.IsChecked });
        var menu = new MenuFlyout();
        foreach (var x in new MenuFlyoutItemBase[]
        {
            _trayStatus,
            new MenuFlyoutSeparator(),
            Item("Open rekordbox", (s, e) => _window?.SwitchTo("rekordbox")),
            Item("Open djay Pro", (s, e) => _window?.SwitchTo("djay")),
            Item("USB export…", (s, e) => { _window?.ShowSection("usb"); _window?.AppWindow.Show(); _window?.Activate(); }),
            new MenuFlyoutSeparator(),
            pause,
            perfLock,
            new MenuFlyoutSeparator(),
            Item("Open TwoLibrary…", (s, e) => { _window?.AppWindow.Show(); _window?.Activate(); }),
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
    }

    private void Quit()
    {
        Bridge.StopAgent();
        _tray?.Dispose();
        _window?.Shutdown();
        Exit();
    }
}
