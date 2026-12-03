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

    var body: some Scene {
        // First scene: the main window opens when the app starts.
        Window("TwoLibrary", id: "main") {
            MainWindow().environmentObject(model)
        }
        .defaultSize(width: 860, height: 560)

        MenuBarExtra {
            MenuBarContent().environmentObject(model)
        } label: {
            Image(systemName: model.status.symbol)
                .accessibilityLabel("TwoLibrary: \(model.status.label)")
        }

        Window("USB Export", id: "usb") {
            USBView().padding().frame(minWidth: 640, minHeight: 420)
        }
    }
}
