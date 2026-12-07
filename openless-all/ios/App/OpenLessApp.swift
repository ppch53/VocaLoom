import OpenLessShared
import SwiftUI
import UIKit

@main
struct VocaLoomApp: App {
  @UIApplicationDelegateAdaptor(KeyboardVoiceAppDelegate.self) private var voiceLifecycle
  @StateObject private var controller = AppController.shared
  @State private var selectedTab = 0
  @Environment(\.scenePhase) private var scenePhase

  @ViewBuilder private var windowContent: some View {
    let root = RootView(controller: controller, tab: $selectedTab)
    #if DEBUG && targetEnvironment(simulator)
    let args = ProcessInfo.processInfo.arguments
    if let index = args.firstIndex(of: "--test-ipad-width"),
      index + 1 < args.count, let width = Double(args[index + 1]), (320...700).contains(width) {
      root.environment(\.horizontalSizeClass, .regular).frame(width: CGFloat(width))
    } else {
      root
    }
    #else
    root
    #endif
  }

  var body: some Scene {
    WindowGroup {
      windowContent
        .id(controller.runtimeID)
        .overlay { if controller.restarting { ProgressView("正在重载应用…").padding(24).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20)) } }
        .tint(AppDesign.accent)
        .modifier(InterfacePreferenceModifier(preferences: controller.interfacePreferences))
        .overlay(alignment: .topTrailing) {
          if controller.preferences.backgroundKeepAlive {
            PiPInlineSource(keepAlive: controller.keepAlive)
              .frame(width: 48, height: 27)
              .padding(12)
              .allowsHitTesting(false)
              .accessibilityHidden(true)
          }
        }
        .onChange(of: scenePhase) { phase in
          if phase == .active { controller.interfacePreferences.reload() }
          controller.foregroundChanged(phase == .active)
        }
    }
  }
}

enum HomeRoute: Hashable { case keyboard, installation }

enum SettingsRoute: Hashable { case keyboardDiagnostics }

struct RootView: View {
  @ObservedObject var controller: AppController
  @Binding var tab: Int
  @State private var homePath: [HomeRoute] = []
  @State private var settingsPath: [SettingsRoute] = []
  @State private var styleSection = StyleLibrarySection.library
  @State private var keyboardVisible = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.horizontalSizeClass) private var horizontalSizeClass
  private struct Destination: Identifiable {
    let id: Int
    let title: LocalizedStringKey
    let icon: String
  }

  private let destinations = [
    Destination(id: 0, title: "概览", icon: "chart.bar.xaxis"),
    Destination(id: 1, title: "历史", icon: "clock"),
    Destination(id: 3, title: "词典", icon: "character.book.closed"),
    Destination(id: 4, title: "风格", icon: "sparkles"),
    Destination(id: 2, title: "设置", icon: "slider.horizontal.3")
  ]

  static func usesSidebar(for size: UserInterfaceSizeClass?, width: CGFloat) -> Bool {
    size == .regular && width >= 680
  }

  private var dockVisible: Bool { !keyboardVisible && !(tab == 0 && !homePath.isEmpty) }

  var body: some View {
    GeometryReader { geometry in
      let useSidebar = Self.usesSidebar(for: horizontalSizeClass, width: geometry.size.width)
      Group {
        if useSidebar {
          sidebar
        } else {
          compactNavigation
        }
      }
      .animation(nil, value: useSidebar)
    }
    .background(AppDesign.canvas)
    .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
      DispatchQueue.main.async { keyboardVisible = true }
    }
    .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
      DispatchQueue.main.async { keyboardVisible = false }
    }
    .onChange(of: controller.shortcutRecording) { recording in
      if recording { tab = 0; homePath.removeAll() }
    }
    .overlay(alignment: .top) {
      if controller.shortcutResultReady {
        Label("转写完成，可点按复制", systemImage: "checkmark.circle")
          .font(.subheadline).padding(.horizontal, 16).padding(.vertical, 10)
          .background(.regularMaterial, in: Capsule())
          .padding(.top, 12).allowsHitTesting(false)
          .accessibilityIdentifier("shortcutResultReady")
      }
    }
    .onOpenURL { url in
      guard url.scheme == "vocaloom-ios" else { return }
      if url.host == "settings" { tab = 2 }
      else if url.host == "keyboard-installation" { homePath = [.installation]; tab = 0 }
      else if url.host == "keyboard-diagnostics" { settingsPath = [.keyboardDiagnostics]; tab = 2 }
      else if url.host == "styles" { tab = 4 }
      else if url.host == "home" { homePath.removeAll(); tab = 0 }
      // Voice activation is handled by KeyboardVoiceSceneDelegate so the
      // system-provided source application survives the SwiftUI URL boundary.
      // Only the matching, fresh keyboard voice request can authorize auto-start.
    }
    .sheet(item: Binding(get: { controller.hostActivation }, set: { value in
      if value == nil { controller.closeHostActivation() }
    })) { _ in HostVoiceActivationView(controller: controller) }
  }

  private var sidebar: some View {
    NavigationSplitView {
      List(selection: Binding<Int?>(get: { tab }, set: { if let selection = $0 { tab = selection } })) {
        ForEach(destinations) { destination in
          Label(destination.title, systemImage: destination.icon)
            .tag(destination.id).accessibilityIdentifier("sidebar-\(destination.id)")
        }
      }
      .listStyle(.sidebar)
      .navigationTitle("VocaLoom")
      .navigationSplitViewColumnWidth(min: 190, ideal: 224, max: 272)
    } detail: {
      page(tab, inSidebar: true)
        .frame(maxWidth: 768)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(AppDesign.canvas)
    }
    .navigationSplitViewStyle(.balanced)
  }

  private var compactNavigation: some View {
    TabView(selection: $tab) {
      ForEach(destinations) { destination in
        page(destination.id)
          .toolbar(.hidden, for: .tabBar)
          .tabItem { Label(destination.title, systemImage: destination.icon) }
          .tag(destination.id)
      }
    }
    .toolbar(.hidden, for: .tabBar)
    .background(DockSafeAreaBridge(height: dockVisible ? 78 : 0).frame(width: 0, height: 0))
    .overlay(alignment: .bottom) {
      ZStack(alignment: .bottom) {
        DockScrim()
        ProductDock(tab: $tab, section: $styleSection, hapticsEnabled: controller.preferences.haptics)
          .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 6)
      }
      .opacity(dockVisible ? 1 : 0)
      .allowsHitTesting(dockVisible)
      .accessibilityHidden(!dockVisible)
    }
    .animation(ProductMotion.resolve(ProductMotion.quick, reduce: reduceMotion), value: dockVisible)
  }

  @ViewBuilder private func page(_ destination: Int, inSidebar: Bool = false) -> some View {
    switch destination {
    case 1:
      NavigationStack { HistoryView(controller: controller, library: controller.library) }
    case 2:
      NavigationStack(path: $settingsPath) {
        SettingsView(controller: controller, onOpenStyles: { tab = 4 }, onOpenRecording: {
          homePath.removeAll()
          tab = 0
        })
        .navigationDestination(for: SettingsRoute.self) { route in
          switch route {
          case .keyboardDiagnostics: DiagnosticLogView()
          }
        }
      }
    case 3:
      NavigationStack { VocabularyView(library: controller.library, controller: controller) }
    case 4:
      NavigationStack {
        StyleLibrarySettingsDestination(controller: controller, section: $styleSection, showsSectionPicker: inSidebar)
      }
    default:
      NavigationStack(path: $homePath) {
        HomeView(controller: controller)
          .navigationDestination(for: HomeRoute.self) { route in
            switch route {
            case .keyboard: KeyboardTrialView(controller: controller)
            case .installation: KeyboardInstallationView(controller: controller)
            }
          }
      }
    }
  }

}
