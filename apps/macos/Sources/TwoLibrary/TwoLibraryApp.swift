import AppKit
import SwiftUI

/// Keeps the agent running in the menu bar when the main window is closed,
/// and brings the window back when the Dock icon is clicked.
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag {
            for w in sender.windows where w.identifier?.rawValue.contains("main") == true || w.title == "TwoLibrary" {
                w.makeKeyAndOrderFront(nil)
                return false
            }
        }
        return true
    }
}

@main
struct TwoLibraryApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var model = AppModel()
    @StateObject private var updater = Updater()

    var body: some Scene {
        // First scene: the main window opens when the app starts.
        Window("TwoLibrary", id: "main") {
            MainWindow().environmentObject(model).environmentObject(updater)
        }
        .defaultSize(width: 1100, height: 720)
        .commands {
            CommandGroup(after: .appInfo) {
                Button("Check for Updates…") { updater.checkForUpdates() }
                    .disabled(!updater.canCheck)
            }
        }

        MenuBarExtra {
            MenuBarContent().environmentObject(model).environmentObject(updater)
        } label: {
            Image(systemName: model.status.symbol)
                .accessibilityLabel("TwoLibrary: \(model.status.label)")
        }

    }
}
