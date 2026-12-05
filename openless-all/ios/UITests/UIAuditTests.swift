import XCTest

/// Screenshot tour used by the iOS UI redesign. It only navigates and captures;
/// it never changes user data. Output directory/prefix come from
/// TEST_RUNNER_AUDIT_DIR / TEST_RUNNER_AUDIT_PREFIX (set by xcodebuild).
@MainActor
final class UIAuditTests: XCTestCase {
  private var dir: String { ProcessInfo.processInfo.environment["AUDIT_DIR"] ?? "/tmp/openless-audit" }
  private var prefix: String { ProcessInfo.processInfo.environment["AUDIT_PREFIX"] ?? "audit" }
  override func setUpWithError() throws {
    continueAfterFailure = true
    XCUIDevice.shared.orientation = .portrait
    try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
  }
  private func shot(_ name: String, wait: TimeInterval = 0.8) {
    Thread.sleep(forTimeInterval: wait)
    let png = XCUIScreen.main.screenshot().pngRepresentation
    try? png.write(to: URL(fileURLWithPath: "\(dir)/\(prefix)-\(name).png"))
  }
  private func selectTab(_ app: XCUIApplication, _ id: Int) {
    let sidebar = app.staticTexts["sidebar-\(id)"]
    if sidebar.exists { sidebar.tap() }
    else if id == 4 { app.tabBars["styleDock"].buttons["dockStyles"].tap() }
    else {
      let titles = [0: "概览", 1: "历史", 2: "设置", 3: "词典"]
      app.tabBars["primaryDock"].buttons.matching(
        NSPredicate(format: "identifier == %@ OR label == %@", "dockTab-\(id)", titles[id] ?? "")
      ).firstMatch.tap()
    }
  }

  private func launchAudit() -> XCUIApplication {
    let environment = ProcessInfo.processInfo.environment
    if environment["AUDIT_LANDSCAPE"] == "1" { XCUIDevice.shared.orientation = .landscapeLeft }
    let app = XCUIApplication()
    app.launchArguments = ["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
    if let width = environment["AUDIT_WIDTH"] {
      app.launchArguments += ["--test-ipad-width", width]
    }
    app.launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10))
    return app
  }

  func testSetupTour() {
    let app = launchAudit()
    app.buttons["keyboardSetup"].tap()
    XCTAssertTrue(app.buttons["允许麦克风访问"].waitForExistence(timeout: 5) ||
      app.staticTexts["已允许麦克风访问"].exists)
    shot("setup-1-microphone")
    show(app.buttons["openSystemSettings"], in: app)
    shot("setup-2-keyboard")
    let automatic = app.switches["切到语音键盘时自动开录"]
    show(automatic, in: app)
    XCTAssertEqual(automatic.value as? String, "0")
    shot("setup-3-automatic-recording")
    let models = app.buttons["setupCloudModels"]
    show(models, in: app)
    shot("setup-4-cloud-models")
    let shortcuts = ProcessInfo.processInfo.environment["AUDIT_VARIANT"] == "sidestore"
    if shortcuts {
      let instructions = app.staticTexts["shortcutRecordingInstructions"]
      show(instructions, in: app)
      XCTAssertFalse(app.staticTexts["在控制中心添加录音控件。"].exists)
    }
    shot("setup-system-recording")
    if !models.isHittable { app.swipeDown() }
    models.tap()
    XCTAssertTrue(app.segmentedControls["pipelinePicker"].waitForExistence(timeout: 10))
    shot("cloud-asr-llm")
    let decision = app.buttons["Decision 模型"]
    show(decision, in: app)
    decision.tap()
    shot("cloud-decision")
    app.navigationBars["Decision 模型"].buttons.firstMatch.tap()
    let pipeline = app.segmentedControls["pipelinePicker"]
    if !pipeline.isHittable { app.swipeDown() }
    pipeline.buttons["音频模型"].tap()
    shot("cloud-omni")
  }

  func testTour() {
    let app = launchAudit()
    shot("home", wait: 2)
    app.swipeUp(); shot("home-scrolled")
    app.swipeUp(); shot("home-bottom")
    app.swipeDown(); app.swipeDown()
    if app.buttons["keyboardSetup"].exists {
      app.buttons["keyboardSetup"].tap()
      shot("keyboard-install")
      app.navigationBars["添加键盘"].buttons.firstMatch.tap()
    }
    if app.buttons["openKeyboardTrial"].exists || { app.swipeUp(); return app.buttons["openKeyboardTrial"].exists }() {
      app.buttons["openKeyboardTrial"].tap(); shot("keyboard-trial")
      app.navigationBars["试用键盘"].buttons.firstMatch.tap()
    }
    selectTab(app, 1); shot("history")
    selectTab(app, 3); shot("dictionary")
    selectTab(app, 2); shot("settings")
    app.swipeUp(); shot("settings-scrolled")
    for (id, name, title) in [
      ("openInterfacePreferences", "interface", "界面语言与外观"),
      ("openAccountSettings", "account", "我的主页"),
      ("audioEnhancementSettings", "audio", "语音增强"),
      ("openHelp", "help", "帮助中心"),
      ("openReleaseNotes", "release-notes", "版本说明"),
      ("openPrivacy", "privacy", "隐私与数据"),
      ("openLicenses", "licenses", "开源许可")
    ] {
      app.swipeDown(); app.swipeDown()
      let row = app.buttons[id]
      show(row, in: app)
      guard row.isHittable else { continue }
      row.tap()
      let bar = app.navigationBars[title]
      guard bar.waitForExistence(timeout: 3) else {
        XCTFail("Could not navigate to \(title)")
        if app.keyboards.firstMatch.exists { app.swipeUp() }
        continue
      }
      shot("settings-\(name)")
      if name == "account" {
        show(app.textFields["customSyncServer"], in: app)
        shot("settings-sync")
      }
      bar.buttons.firstMatch.tap()
    }
    selectTab(app, 4)
    shot("styles-library", wait: 1.5)
    let detail = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "styleDetail-")).firstMatch
    if detail.exists { detail.tap(); shot("style-detail"); app.navigationBars.buttons.firstMatch.tap() }
    guard app.tabBars["styleDock"].exists else { return }
    app.tabBars["styleDock"].buttons["dockStyle-market"].tap(); shot("styles-market", wait: 2)
    app.tabBars["styleDock"].buttons["dockStyle-translation"].tap(); shot("styles-translation", wait: 1.2)
    if app.buttons["addTranslationTarget"].exists { app.buttons["addTranslationTarget"].tap(); shot("translation-picker"); }
  }

  private func show(_ element: XCUIElement, in app: XCUIApplication, attempts: Int = 8) {
    for _ in 0..<attempts {
      let search = app.textFields["settingsSearch"]
      let top = search.isHittable ? search.frame.maxY + 6 : app.navigationBars.allElementsBoundByIndex
        .map { $0.frame.maxY }.max() ?? app.frame.minY
      var direction: CGFloat = 1
      if element.exists && element.isHittable {
        let frame = element.frame
        let tabBar = app.tabBars["primaryDock"]
        let bottom = tabBar.isHittable ? tabBar.frame.minY : app.frame.maxY
        if frame.midY < bottom && frame.midY >= top { return }
        if frame.midY < top { direction = -1 }
      }
      app.coordinate(withNormalizedOffset: CGVector(dx: 0.65, dy: 0.60 + direction * 0.18))
        .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.65, dy: 0.60 - direction * 0.18)))
    }
    XCTAssertTrue(element.exists, "Missing element after scrolling: \(element)\n\(app.debugDescription)")
  }
  func testProbeKeyboardSettings() {
    let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
    settings.launch()
    shot("probe-0", wait: 1.5)
    for labels in [["通用", "General"], ["键盘", "Keyboard"], ["键盘", "Keyboards"]] {
      let cell = settings.cells.containing(.staticText, identifier: labels[0]).firstMatch
      let en = settings.cells.containing(.staticText, identifier: labels[1]).firstMatch
      let row = cell.exists ? cell : en
      if !row.exists { for _ in 0..<4 { settings.swipeUp() } }
      if row.exists { row.tap() }
      shot("probe-\(labels[1])", wait: 1.2)
    }
  }
}
