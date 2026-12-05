import XCTest

/// Screenshot tour used by the iOS UI redesign. It only navigates and captures;
/// it never changes user data. Output directory/prefix come from
/// TEST_RUNNER_AUDIT_DIR / TEST_RUNNER_AUDIT_PREFIX (set by xcodebuild).
@MainActor
final class UIAuditTests: XCTestCase {
  private var dir: String { ProcessInfo.processInfo.environment["AUDIT_DIR"] ?? "/tmp/openless-audit" }
  private var prefix: String { ProcessInfo.processInfo.environment["AUDIT_PREFIX"] ?? "audit" }
  override func setUpWithError() throws {
    continueAfterFailure = false
    XCUIDevice.shared.orientation = ProcessInfo.processInfo.environment["AUDIT_LANDSCAPE"] == "1"
      ? .landscapeLeft : .portrait
    try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
  }
  private func shot(_ name: String, wait: TimeInterval = 0.8) {
    Thread.sleep(forTimeInterval: wait)
    let png = XCUIScreen.main.screenshot().pngRepresentation
    try? png.write(to: URL(fileURLWithPath: "\(dir)/\(prefix)-\(name).png"))
  }
  private func selectTab(_ app: XCUIApplication, _ id: Int) {
    let sidebar = app.staticTexts["sidebar-\(id)"]
    if sidebar.exists && sidebar.isHittable { sidebar.tap() }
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
    shot("keyboard-install")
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
    show(models, in: app, forward: !shortcuts)
    models.tap()
    let pipeline = app.segmentedControls["pipelinePicker"]
    XCTAssertTrue(pipeline.waitForExistence(timeout: 10))
    shot("cloud-asr-llm")
    let decision = app.buttons["Decision 模型"]
    show(decision, in: app)
    decision.tap()
    shot("cloud-decision")
    goBack(from: "Decision 模型", in: app)
    show(pipeline, in: app, forward: false)
    let omni = pipeline.buttons["音频模型"]
    XCTAssertTrue(omni.isHittable)
    omni.tap()
    XCTAssertTrue(omni.isSelected)
    shot("cloud-omni")
  }

  func testTour() {
    let app = launchAudit()
    shot("home", wait: 2)
    let trial = app.buttons["openKeyboardTrial"]
    show(trial, in: app)
    shot("home-scrolled")
    trial.tap(); shot("keyboard-trial")
    goBack(from: "试用键盘", in: app)
    selectTab(app, 1); shot("history")
    selectTab(app, 3); shot("dictionary")
    selectTab(app, 2); shot("settings")
    let settings = app.collectionViews["settingsList"]
    XCTAssertTrue(settings.waitForExistence(timeout: 5))
    for (id, name, title) in [
      ("openInterfacePreferences", "interface", "界面语言与外观"),
      ("openAccountSettings", "account", "我的主页"),
      ("audioEnhancementSettings", "audio", "语音增强"),
      ("openHelp", "help", "帮助中心"),
      ("openReleaseNotes", "release-notes", "版本说明"),
      ("openPrivacy", "privacy", "隐私与数据"),
      ("openLicenses", "licenses", "开源许可")
    ] {
      let row = settings.buttons[id]
      show(row, in: app, surface: settings)
      if name == "interface" { shot("settings-scrolled") }
      row.tap()
      XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 5), app.debugDescription)
      shot("settings-\(name)")
      if name == "account" {
        show(app.textFields["customSyncServer"], in: app)
        shot("settings-sync")
      }
      goBack(from: title, in: app)
      XCTAssertTrue(settings.waitForExistence(timeout: 5))
    }
    selectTab(app, 4)
    shot("styles-library", wait: 1.5)
    let detail = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "styleDetail-")).firstMatch
    if detail.exists && detail.isHittable {
      detail.tap(); shot("style-detail")
      app.navigationBars.containing(.button, identifier: "我的风格").firstMatch.buttons["我的风格"].tap()
    }
    let picker = app.segmentedControls["styleSectionPicker"]
    let dock = app.tabBars["styleDock"]
    let isSidebar = app.staticTexts["sidebar-4"].exists
    let market = isSidebar ? picker.buttons["风格市场"] : dockButton(dock, id: "dockStyle-market", title: "风格市场")
    XCTAssertTrue(market.waitForExistence(timeout: 5))
    market.tap()
    XCTAssertTrue(app.textFields["styleMarketQuery"].waitForExistence(timeout: 5))
    shot("styles-market")
    let translation = isSidebar ? picker.buttons["翻译目标"] : dockButton(dock, id: "dockStyle-translation", title: "翻译目标")
    translation.tap()
    XCTAssertTrue(app.buttons["addTranslationTarget"].waitForExistence(timeout: 5))
    shot("styles-translation")
    let addTarget = app.buttons["addTranslationTarget"]
    if addTarget.exists && addTarget.isEnabled { addTarget.tap(); shot("translation-picker") }
  }

  private func dockButton(_ dock: XCUIElement, id: String, title: String) -> XCUIElement {
    dock.buttons.matching(NSPredicate(format: "identifier == %@ OR label == %@", id, title)).firstMatch
  }

  private func goBack(from title: String, in app: XCUIApplication) {
    let back = app.navigationBars[title].buttons.firstMatch
    XCTAssertTrue(back.waitForExistence(timeout: 5))
    back.tap()
  }

  private func show(_ element: XCUIElement, in app: XCUIApplication,
                    surface: XCUIElement? = nil, forward: Bool = true) {
    let target = surface ?? app
    let frame = target.frame.intersection(app.frame)
    let search = app.textFields["settingsSearch"]
    let searchBottom = search.exists && search.isHittable ? search.frame.maxY : frame.minY
    let navBottom = app.navigationBars.allElementsBoundByIndex
      .filter { $0.frame.intersects(frame) }.map { $0.frame.maxY }.max() ?? frame.minY
    let dock = app.tabBars["primaryDock"]
    let bottom = dock.exists && dock.isHittable ? min(dock.frame.minY, frame.maxY) : frame.maxY
    let top = max(frame.minY, searchBottom, navBottom)
    let x = frame.midX
    let upper = top + (bottom - top) * 0.22
    let lower = top + (bottom - top) * 0.82
    let origin = app.coordinate(withNormalizedOffset: .zero)
    for _ in 0..<10 {
      var towardBottom = forward
      if element.exists && element.isHittable {
        let center = element.frame.midY
        if (top..<bottom).contains(center) { return }
        towardBottom = center >= bottom
      }
      origin.withOffset(CGVector(dx: x - app.frame.minX, dy: (towardBottom ? lower : upper) - app.frame.minY))
        .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(
          dx: x - app.frame.minX, dy: (towardBottom ? upper : lower) - app.frame.minY)))
    }
    XCTFail("Could not reveal \(element)\n\(app.debugDescription)")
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
