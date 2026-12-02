using System.Text.Json.Nodes;
using H.NotifyIcon;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace TwoLibrary;

public partial class App : Application
{
    private MainWindow? _window;
    private TaskbarIcon? _tray;
    public static App Current2 => (App)Application.Current;

    public App()
    {
        InitializeComponent();
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        _window = new MainWindow();
        _tray = (TaskbarIcon)Resources["TrayIcon"];
        _tray.ForceCreate();
        _window.Activate();
        Bridge.StartAgent(status => _window.DispatcherQueue.TryEnqueue(() => OnStatus(status)));
    }

    private void OnStatus(JsonNode status)
    {
        _window?.ShowStatus(status);
        var state = status["state"]?.GetValue<string>() ?? "blocked";
        var msg = status["message"]?.GetValue<string>() ?? "";
        if (_tray?.ContextFlyout is MenuFlyout f && f.Items[0] is MenuFlyoutItem item)
        {
            item.Text = $"{MainWindow.Label(state)} — {msg}";
        }
        if (_tray != null) _tray.ToolTipText = $"TwoLibrary: {MainWindow.Label(state)}";
    }

    private void OpenRekordbox_Click(object sender, RoutedEventArgs e) => _window?.SwitchTo("rekordbox");
    private void OpenDjay_Click(object sender, RoutedEventArgs e) => _window?.SwitchTo("djay");
    private void ShowUsb_Click(object sender, RoutedEventArgs e) { _window?.ShowSection("usb"); _window?.Activate(); }
    private void ShowWindow_Click(object sender, RoutedEventArgs e) { _window?.Activate(); }

    private async void Pause_Click(object sender, RoutedEventArgs e)
    {
        var paused = (sender as ToggleMenuFlyoutItem)?.IsChecked ?? false;
        await Bridge.CallAsync("config_set", new JsonObject { ["auto_sync"] = !paused });
    }

    private async void Lock_Click(object sender, RoutedEventArgs e)
    {
        var locked = (sender as ToggleMenuFlyoutItem)?.IsChecked ?? false;
        await Bridge.CallAsync("config_set", new JsonObject { ["performance_lock"] = locked });
    }

    private void Quit_Click(object sender, RoutedEventArgs e)
    {
        Bridge.StopAgent();
        _tray?.Dispose();
        _window?.Close();
        Exit();
    }
}
