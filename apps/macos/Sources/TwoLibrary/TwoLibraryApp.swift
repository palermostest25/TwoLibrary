import SwiftUI

@main
struct TwoLibraryApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            MenuBarContent().environmentObject(model)
        } label: {
            Image(systemName: model.status.symbol)
                .accessibilityLabel("TwoLibrary: \(model.status.label)")
        }

        Window("TwoLibrary", id: "main") {
            MainWindow().environmentObject(model)
        }
        .defaultSize(width: 860, height: 560)

        Window("USB Export", id: "usb") {
            USBView().padding().frame(minWidth: 640, minHeight: 420)
        }
    }
}
