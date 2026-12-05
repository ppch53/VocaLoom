import SwiftUI
import Testing
@testable import VocaLoom

@MainActor struct AdaptiveNavigationTests {
  @Test func narrowOverviewChartUsesFewerDateLabels() {
    #expect(OverviewMetricsView.axisDayStride(period: 7, chartWidth: 260) == 3)
    #expect(OverviewMetricsView.axisDayStride(period: 30, chartWidth: 260) == 10)
    #expect(OverviewMetricsView.axisDayStride(period: 7, chartWidth: 420) == 2)
    #expect(OverviewMetricsView.axisDayStride(period: 30, chartWidth: 420) == 7)
  }

  @Test func regularWidthUsesTheSidebarAndCompactSplitUsesTheDock() {
    #expect(RootView.usesSidebar(for: .regular, width: 820))
    #expect(RootView.usesSidebar(for: .regular, width: 680))
    #expect(!RootView.usesSidebar(for: .regular, width: 679))
    #expect(!RootView.usesSidebar(for: .compact, width: 680))
    #expect(!RootView.usesSidebar(for: nil, width: 820))
  }
}
