import SwiftUI
import Testing
@testable import VocaLoom

@MainActor struct AdaptiveNavigationTests {
  @Test func regularWidthUsesTheSidebarAndCompactSplitUsesTheDock() {
    #expect(RootView.usesSidebar(for: .regular))
    #expect(!RootView.usesSidebar(for: .compact))
    #expect(!RootView.usesSidebar(for: nil))
  }
}
