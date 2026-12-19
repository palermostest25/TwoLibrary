import AppKit
import SwiftUI

// Liquid Glass on macOS 26 (built with the macOS 26 SDK), translucent
// materials on earlier systems. Everything visual goes through these helpers
// so the two looks stay consistent.

extension View {
    /// A glass panel with rounded corners.
    @ViewBuilder
    func glassPanel(cornerRadius: CGFloat = 18, tint: Color? = nil, interactive: Bool = false) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26.0, *) {
            self.glassEffect(
                (tint.map { Glass.regular.tint($0.opacity(0.18)) } ?? Glass.regular).interactive(interactive),
                in: .rect(cornerRadius: cornerRadius)
            )
        } else {
            materialPanel(cornerRadius: cornerRadius, tint: tint)
        }
        #else
        materialPanel(cornerRadius: cornerRadius, tint: tint)
        #endif
    }

    func materialPanel(cornerRadius: CGFloat, tint: Color?) -> some View {
        background {
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                .fill(.regularMaterial)
                .overlay {
                    if let tint {
                        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).fill(tint.opacity(0.08))
                    }
                }
                .overlay(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).strokeBorder(.white.opacity(0.12), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.12), radius: 10, y: 4)
        }
    }

    /// The prominent action of a page. Pass `large: false` inside a row of
    /// small buttons so it lines up with them.
    @ViewBuilder
    func primaryAction(large: Bool = true) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26.0, *) {
            self.buttonStyle(.glassProminent).controlSize(large ? .large : .small)
        } else {
            self.buttonStyle(.borderedProminent).controlSize(large ? .large : .small)
        }
        #else
        self.buttonStyle(.borderedProminent).controlSize(large ? .large : .small)
        #endif
    }

    /// A secondary action next to a primary one.
    @ViewBuilder
    func secondaryAction() -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26.0, *) {
            self.buttonStyle(.glass)
        } else {
            self.buttonStyle(.bordered)
        }
        #else
        self.buttonStyle(.bordered)
        #endif
    }

    /// Groups glass shapes so they blend into each other (macOS 26).
    @ViewBuilder
    func glassGroup(spacing: CGFloat = 16) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26.0, *) {
            GlassEffectContainer(spacing: spacing) { self }
        } else {
            self
        }
        #else
        self
        #endif
    }

    /// The soft colour field the glass sits on.
    func pageBackground() -> some View {
        background {
            ZStack {
                Color(nsColor: .windowBackgroundColor)
                LinearGradient(
                    colors: [Color.accentColor.opacity(0.16), Color.purple.opacity(0.10), Color.teal.opacity(0.10)],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                RadialGradient(colors: [Color.pink.opacity(0.10), .clear], center: .bottomLeading, startRadius: 20, endRadius: 520)
            }
            .ignoresSafeArea()
        }
    }
}

/// Page title with an optional subtitle, used at the top of every page.
struct PageHeader<Trailing: View>: View {
    let title: String
    var subtitle: String? = nil
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.largeTitle.weight(.semibold))
                if let s = subtitle { Text(s).foregroundStyle(.secondary) }
            }
            Spacer()
            trailing
        }
    }
}

extension PageHeader where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil) {
        self.init(title: title, subtitle: subtitle) { EmptyView() }
    }
}

/// A big number with a caption.
struct CountStat: View {
    let value: Int?
    let label: String
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(value.map { $0.formatted() } ?? "—").font(.title2.weight(.semibold)).monospacedDigit()
            Text(label).font(.caption).foregroundStyle(.secondary)
        }
    }
}

/// Whether rekordbox or djay is open, shown the same way on every page:
/// closed (green) is ready to receive changes, open (orange) is not.
struct RunningBadge: View {
    let running: Bool?
    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(text).font(.caption).foregroundStyle(.secondary)
        }
        .help(running == true ? "Open — quit it before syncing so it can receive changes" : (running == false ? "Closed — ready to receive changes" : "TwoLibrary cannot tell whether it is open"))
    }
    private var text: String {
        switch running {
        case .some(true): return "Open"
        case .some(false): return "Closed"
        case .none: return "Unknown"
        }
    }
    private var color: Color {
        switch running {
        case .some(true): return .orange
        case .some(false): return .green
        case .none: return Color.secondary.opacity(0.4)
        }
    }
}
