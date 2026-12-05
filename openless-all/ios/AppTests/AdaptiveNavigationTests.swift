import SwiftUI
import Testing
@testable import VocaLoom

@MainActor struct AdaptiveNavigationTests {
  @Test func regularWidthUsesTheSidebarAndCompactSplitUsesTheDock() {
    #expect(RootView.usesSidebar(for: .regular, width: 820))
    #expect(RootView.usesSidebar(for: .regular, width: 680))
    #expect(!RootView.usesSidebar(for: .regular, width: 679))
    #expect(!RootView.usesSidebar(for: .compact, width: 680))
    #expect(!RootView.usesSidebar(for: nil, width: 820))
  }
}
