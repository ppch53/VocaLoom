import XCTest
import OpenLessShared
import CoreFoundation
import UIKit

@MainActor
final class OpenLessUITests: XCTestCase {
  override func setUpWithError() throws {
    continueAfterFailure = false
    XCUIDevice.shared.orientation = .portrait
  }

  private func launch(arguments: [String] = []) -> XCUIApplication {
    let app = XCUIApplication()
    app.launchArguments = arguments
    app.launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10))
    return app
  }
  private func show(_ element: XCUIElement, in app: XCUIApplication, attempts: Int = 8) {
    for _ in 0..<attempts {
      if element.exists && element.isHittable {
        let frame = element.frame
        let tabBar = app.tabBars["primaryDock"]
        let bottom = tabBar.exists ? tabBar.frame.minY - 8 : app.frame.maxY - 8
        if frame.minY >= 95 && frame.maxY <= bottom { return }
      }
      app.swipeUp()
    }
    XCTAssertTrue(element.exists, "Missing element after scrolling: \(element)\n\(app.debugDescription)")
  }
  private func capture(_ app: XCUIApplication, name: String) {
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 3))
    // App-scoped screenshots in the iOS 27 simulator can be cropped using
    // stale portrait bounds after rotation. Capture the actual display.
    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
  private func expectValue(_ value: String, on element: XCUIElement) {
    let update = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: element)
    // Host text and keyboard actions cross process boundaries. This verifies
    // the eventual edit, not simulator responsiveness under competing builds.
    XCTAssertEqual(XCTWaiter.wait(for: [update], timeout: 30), .completed, element.debugDescription)
  }
  private func openEditor(_ app: XCUIApplication) -> XCUIElement {
    let link = app.buttons["openKeyboardTrial"]
    show(link, in: app)
    link.tap()
    let trial = app.navigationBars.matching(NSPredicate(
      format: "identifier IN %@", ["试用键盘", "Try the keyboard"])).firstMatch
    XCTAssertTrue(trial.waitForExistence(timeout: 5), app.debugDescription)
    let editor = app.textViews["keyboardTestEditor"]
    XCTAssertTrue(editor.waitForExistence(timeout: 5))
    editor.tap()
    return editor
  }
  private func keyboardModeEntry(in app: XCUIApplication) -> XCUIElement {
    app.buttons["speakButton"]
  }
  private func selectVocaLoom(_ app: XCUIApplication) {
    if keyboardModeEntry(in: app).waitForExistence(timeout: 3) { return }
    // iOS can cycle only recently used keyboards on a short tap. Prefer the
    // explicit input-method menu; retain cycling for runtimes that dismiss the
    // menu when a synthetic long press lifts.
    for _ in 0..<6 {
      // Fresh simulators show either the QuickPath or keyboard-switching
      // tutorial. The latter may stay English even in a Chinese test run.
      let tutorial = app.staticTexts.matching(NSPredicate(format:
        "label IN %@", ["滑动手指将字母拼成词以快速键入。", "Quickly Change Keyboards",
                       "快速切换键盘", "Slide your finger across the letters to type."])).firstMatch
      if tutorial.exists {
        app.buttons.matching(NSPredicate(format: "label IN %@", ["继续", "Continue"])).firstMatch.tap()
      }
      let next = app.buttons.matching(NSPredicate(format: "label IN %@", ["Next keyboard", "下一个键盘", "下一键盘", "切换输入法"])).firstMatch
      guard next.waitForExistence(timeout: 5) else {
        capture(app, name: "keyboard-not-visible-after-editor-focus")
        XCTFail(app.debugDescription); return
      }
      next.press(forDuration: 1)
      let openless = app.descendants(matching: .any).matching(NSPredicate(
        format: "label IN %@", ["VocaLoom", "VocaLoom — VocaLoom"])).firstMatch
      if openless.waitForExistence(timeout: 1), openless.isHittable {
        openless.tap()
        if keyboardModeEntry(in: app).waitForExistence(timeout: 8) {
          capture(app, name: "selected-extension-surface")
          return
        }
      }
      next.tap()
      if keyboardModeEntry(in: app).waitForExistence(timeout: 5) {
        capture(app, name: "selected-extension-surface")
        return
      }
    }
    XCTFail(app.debugDescription)
  }

  private func installKeyboard(in app: XCUIApplication, fullAccess: Bool = false) {
    let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
    settings.launch()
    let add = settings.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ OR label BEGINSWITH %@", "添加新键盘", "Add New Keyboard")).firstMatch
    if !add.exists {
      for _ in 0..<6 {
        if settings.navigationBars["设置"].exists || settings.navigationBars["Settings"].exists { break }
        settings.navigationBars.buttons.firstMatch.tap()
      }
      for _ in 0..<4 { settings.swipeDown() }
      let keyboards = settings.cells["KEYBOARDS"]
      for (labels, destination, rowIdentifier) in [
        (["通用", "General"], settings.navigationBars.matching(
          NSPredicate(format: "identifier IN %@", ["通用", "General"])).firstMatch, nil as String?),
        (["键盘", "Keyboard"], keyboards, nil),
        (["键盘", "Keyboards"], add, "KEYBOARDS")
      ] {
        for attempt in 0..<3 {
          let chinese = settings.cells.containing(.staticText, identifier: labels[0]).firstMatch
          let english = settings.cells.containing(.staticText, identifier: labels[1]).firstMatch
          let row = rowIdentifier.map { settings.cells[$0] } ?? (chinese.exists ? chinese : english)
          if !row.exists || !row.isHittable { show(row, in: settings) }
          row.tap()
          if destination.waitForExistence(timeout: 4) { break }
          if attempt < 2 { settings.navigationBars.buttons.firstMatch.tap() }
        }
        XCTAssertTrue(destination.exists, settings.debugDescription)
      }
    }
    // The freshly installed extension first appears under the containing app's
    // identifier. Wait for the actual extension row before opening its settings.
    let keyboard = settings.cells["com.vocaloom.ios.keyboard"]
    if !keyboard.exists {
      let addPage = settings.navigationBars.matching(NSPredicate(format:
        "identifier IN %@ OR label IN %@", ["添加新键盘", "Add New Keyboard"], ["添加新键盘", "Add New Keyboard"])).firstMatch
      if !addPage.exists {
        XCTAssertTrue(add.waitForExistence(timeout: 8))
        add.tap()
      }
      let installRow = settings.cells["com.vocaloom.ios"]
      for _ in 0..<3 {
        guard !keyboard.exists else { break }
        for _ in 0..<10 {
          if installRow.exists && installRow.isHittable && installRow.frame.midY < settings.frame.maxY - 160 { break }
          settings.swipeUp()
        }
        XCTAssertTrue(installRow.exists && installRow.isHittable, settings.debugDescription)
        installRow.tap()
        if keyboard.waitForExistence(timeout: 12) { break }
        guard addPage.exists else { break }
      }
    }
    // Normalize persisted simulator preferences, not a physical device. A
    // previous manual run must not silently turn this into a Full Access test.
    XCTAssertTrue(keyboard.waitForExistence(timeout: 8), settings.debugDescription)
    let ready = XCTNSPredicateExpectation(
      predicate: NSPredicate(format: "hittable == true AND enabled == true"), object: keyboard)
    XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 5), .completed, settings.debugDescription)
    let access = settings.switches.firstMatch
    for _ in 0..<3 {
      keyboard.tap()
      if access.waitForExistence(timeout: 8) { break }
      // A freshly registered extension can leave Preferences on this list
      // after the first tap. Retry only this idempotent navigation, never input.
      guard add.exists, keyboard.exists, keyboard.isHittable else { break }
    }
    XCTAssertTrue(access.exists, settings.debugDescription)
    let desiredAccess = fullAccess ? "1" : "0"
    if access.value as? String != desiredAccess {
      // Prefer the nested switch over the enclosing accessibility row.
      if let toggle = settings.switches.allElementsBoundByIndex.first(where: { $0.frame.width < 100 && $0.isHittable }) {
        toggle.tap()
      } else { access.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap() }
      if fullAccess, settings.alerts.firstMatch.waitForExistence(timeout: 2) {
        let allow = settings.alerts.buttons.matching(NSPredicate(format: "label IN %@", ["允许", "Allow"])).firstMatch
        XCTAssertTrue(allow.exists, settings.debugDescription)
        allow.tap()
      }
      let update = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", desiredAccess), object: access)
      XCTAssertEqual(XCTWaiter.wait(for: [update], timeout: 8), .completed, settings.debugDescription)
    }
    XCTAssertEqual(access.value as? String, desiredAccess)
    capture(settings, name: fullAccess ? "keyboard-full-access-on" : "keyboard-full-access-off")
    app.terminate()
    app.launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10))
  }

  func testAdaptiveNavigationSmoke() {
    let iPad = UIDevice.current.userInterfaceIdiom == .pad
    if iPad { XCUIDevice.shared.orientation = .landscapeLeft }
    let app = launch()
    if iPad {
      let sidebarSettings = app.staticTexts["sidebar-2"]
      XCTAssertTrue(sidebarSettings.waitForExistence(timeout: 10), app.debugDescription)
      XCTAssertFalse(app.tabBars["primaryDock"].exists)
      for page in [1, 3, 4, 2, 0] {
        let row = app.staticTexts["sidebar-\(page)"]
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
      }
      capture(app, name: "ipad-regular-sidebar")
      app.terminate()
      let narrowApp = launch(arguments: ["--test-ipad-width", "390"])
      verifyCompactNavigation(narrowApp)
      XCTAssertLessThan(narrowApp.tabBars["primaryDock"].frame.width, 430)
      capture(narrowApp, name: "ipad-390-point-compact-dock")
      narrowApp.terminate()
      let halfWidthApp = launch(arguments: ["--test-ipad-width", "620"])
      XCTAssertTrue(halfWidthApp.tabBars["primaryDock"].waitForExistence(timeout: 10))
      XCTAssertFalse(halfWidthApp.descendants(matching: .any).matching(identifier: "sidebar-2").firstMatch.exists)
      capture(halfWidthApp, name: "ipad-620-point-compact-dock")
    } else {
      verifyCompactNavigation(app)
      capture(app, name: "iphone-compact-dock")
      app.buttons["keyboardSetup"].tap()
      let settings = app.buttons["openSystemSettings"]
      show(settings, in: app)
      XCTAssertTrue(settings.isHittable)
      XCTAssertFalse(app.tabBars["primaryDock"].isHittable)
      capture(app, name: "iphone-keyboard-setup")
      let cloud = app.buttons["setupCloudModels"]
      show(cloud, in: app)
      XCTAssertTrue(cloud.isHittable)
      capture(app, name: "iphone-cloud-setup")
    }
  }

  private func verifyCompactNavigation(_ app: XCUIApplication) {
    let dock = app.tabBars["primaryDock"]
    XCTAssertTrue(dock.waitForExistence(timeout: 10), app.debugDescription)
    XCTAssertFalse(app.descendants(matching: .any).matching(identifier: "sidebar-2").firstMatch.exists)
    func tap(_ tabBar: XCUIElement, id: String, labels: [String]) {
      // UIKit can rebuild a tab item with its accessible label during dock transitions.
      let item = tabBar.buttons.matching(
        NSPredicate(format: "identifier == %@ OR label IN %@", id, labels)
      ).firstMatch
      XCTAssertTrue(item.waitForExistence(timeout: 10), app.debugDescription)
      item.tap()
    }
    tap(dock, id: "dockTab-1", labels: ["历史", "History"])
    tap(dock, id: "dockTab-2", labels: ["设置", "Settings"])
    tap(app.tabBars["styleDock"], id: "dockStyles", labels: ["风格", "Styles"])
    XCTAssertTrue(app.textFields["installedStyleQuery"].waitForExistence(timeout: 10))
    tap(dock, id: "dockTab-3", labels: ["词典", "Dictionary"])
    XCTAssertTrue(app.buttons["searchVocabulary"].waitForExistence(timeout: 10))
    tap(dock, id: "dockTab-0", labels: ["概览", "Overview"])
    XCTAssertTrue(app.buttons["keyboardSetup"].waitForExistence(timeout: 10))
    let trial = app.buttons["openKeyboardTrial"]
    show(trial, in: app)
    XCTAssertTrue(trial.label.contains("试用语音键盘") || trial.label.contains("Try voice input"), trial.debugDescription)
    app.swipeDown()
  }

  func testDeveloperModeReloadStartsWithoutLLMAndCanExit() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let version = app.buttons["appVersion"]
    show(version, in: app)
    version.tap(); version.tap(); version.tap()
    let unlock = app.alerts["开启开发者模式？"]
    XCTAssertTrue(unlock.waitForExistence(timeout: 3))
    unlock.buttons["重载并开启"].tap()
    XCTAssertTrue(app.buttons["configureCloudVoice"].waitForExistence(timeout: 10))
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let developer = app.buttons["openDeveloperSettings"]
    show(developer, in: app)
    developer.tap()
    let pipeline = app.segmentedControls["pipelinePicker"]
    XCTAssertTrue(pipeline.waitForExistence(timeout: 10), app.debugDescription)
    XCTAssertEqual(app.switches["enablePolish"].value as? String, "0")
    XCTAssertTrue(app.buttons["addProvider-asr"].exists)
    XCTAssertTrue(app.buttons["addProvider-llm"].exists)
    XCTAssertFalse(app.staticTexts["developerError"].exists, app.debugDescription)
    capture(app, name: "developer-raw-defaults-real-core")
    app.buttons["savePipeline"].tap()
    let saved = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: app.buttons["savePipeline"])
    XCTAssertEqual(XCTWaiter.wait(for: [saved], timeout: 5), .completed)
    XCTAssertFalse(app.staticTexts["developerError"].exists, app.debugDescription)
    let exit = app.buttons["exitDeveloperMode"]
    show(exit, in: app)
    exit.tap()
    XCTAssertTrue(app.buttons["configureCloudVoice"].waitForExistence(timeout: 10))
    app.tabBars["primaryDock"].buttons["设置"].tap()
    XCTAssertFalse(app.buttons["openDeveloperSettings"].exists)
    capture(app, name: "developer-exit-reloaded-standard-mode")
  }

  func testFirstLaunchShowsHonestCapabilityState() {
    let app = launch()
    XCTAssertTrue(app.staticTexts["VocaLoom"].waitForExistence(timeout: 10))
    capture(app, name: "home-redesigned")
    let configure = app.buttons["configureCloudVoice"]
    show(configure, in: app)
    XCTAssertTrue(configure.isEnabled, "Real Core must initialize before model setup")
    show(app.staticTexts["keyboardVoiceBoundary"], in: app)
    app.tabBars["primaryDock"].buttons["设置"].tap()
    XCTAssertTrue(app.navigationBars["设置"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["收集接口诊断（不启动小窗）"].exists, "Diagnostics belong on their own page")
    capture(app, name: "settings-redesigned")
  }
  func testHomeAndSettingsTextClippingAudit() throws {
    guard #available(iOS 17, *) else { throw XCTSkip("System accessibility audit requires iOS 17; layout remains native on iOS 16") }
    let app = launch()
    let configure = app.buttons["configureCloudVoice"]
    show(configure, in: app)
    try app.performAccessibilityAudit(for: .textClipped)
    capture(app, name: "home-preparation-readable")
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let picker = app.switches["automaticRecordingToggle"]
    show(picker, in: app)
    try app.performAccessibilityAudit(for: .textClipped)
    capture(app, name: "settings-values-readable")
  }

  func testHomeScrollingDoesNotRequestPermissionOrRecord() {
    let app = launch()
    let configure = app.buttons["configureCloudVoice"]
    XCTAssertTrue(configure.waitForExistence(timeout: 5))
    app.scrollViews.firstMatch.swipeUp()
    app.scrollViews.firstMatch.swipeDown()
    XCTAssertEqual(app.alerts.count, 0, "Scrolling must not request speech resources")
    XCTAssertTrue(configure.isEnabled, "A scroll cannot begin model setup")
    XCTAssertFalse(app.staticTexts["正在聆听"].exists)
  }

  func testHistoryManagementRequiresConfirmation() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["历史"].tap()
    XCTAssertTrue(app.navigationBars["历史"].waitForExistence(timeout: 5))
    let first = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "historyEntry-")).firstMatch
    let empty = app.staticTexts["还没有识别记录"]
    let ready = NSPredicate { _, _ in empty.exists || first.exists }
    XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: ready, object: app)], timeout: 10), .completed)
    let hadRecords = first.exists
    app.buttons["historyActions"].tap()
    let clear = app.buttons["清空历史"]
    XCTAssertTrue(clear.waitForExistence(timeout: 3))
    XCTAssertEqual(clear.isEnabled, hadRecords)
    if hadRecords {
      clear.tap()
      XCTAssertTrue(app.staticTexts["清空本机识别历史及其录音？"].waitForExistence(timeout: 3))
      app.buttons["取消"].tap()
      XCTAssertTrue(first.exists, "Cancelling must preserve actual history")
    }
  }
  func testProductLibraryNavigationDoesNotMutateUserData() {
    let app = launch()
    XCTAssertTrue(app.tabBars["primaryDock"].buttons["概览"].exists)
    let records = app.staticTexts["overviewRecords"]
    show(records, in: app)
    XCTAssertTrue(records.exists)
    let period = app.segmentedControls["overviewPeriod"]
    show(period, in: app)
    period.buttons["近 30 天"].tap()
    XCTAssertTrue(app.staticTexts["overviewPeriodTotal"].exists)
    capture(app, name: "product-library-overview-30-days")
    app.tabBars["primaryDock"].buttons["历史"].tap()
    let menu = app.buttons["historyActions"]
    XCTAssertTrue(menu.waitForExistence(timeout: 5))
    menu.tap()
    XCTAssertTrue(app.buttons["刷新"].waitForExistence(timeout: 3))
    app.buttons["刷新"].tap()
    app.tabBars["primaryDock"].buttons["词典"].tap()
    let add = app.buttons["addVocabulary"]
    XCTAssertTrue(add.waitForExistence(timeout: 5))
    add.tap()
    XCTAssertTrue(app.textFields["vocabularyPhrase"].waitForExistence(timeout: 3))
    capture(app, name: "product-library-add-word-no-keyboard-required")
    app.buttons["取消"].tap()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let theme = app.buttons["openInterfacePreferences"]
    show(theme, in: app)
    XCTAssertTrue(theme.exists)
    let help = app.buttons["openHelp"]
    show(help, in: app)
    help.tap()
    XCTAssertTrue(app.navigationBars["帮助中心"].waitForExistence(timeout: 3))
    app.navigationBars.buttons.firstMatch.tap()
    let notes = app.buttons["openReleaseNotes"]
    show(notes, in: app)
    notes.tap()
    XCTAssertTrue(app.navigationBars["版本说明"].waitForExistence(timeout: 3))
    capture(app, name: "product-library-release-notes")
  }

  func testStyleAndAccountPagesExposeActualLocalState() {
    let app = launch()
    app.tabBars["styleDock"].buttons["dockStyles"].tap()
    let sections = app.tabBars["styleDock"].buttons["dockStyle-library"]
    XCTAssertTrue(sections.waitForExistence(timeout: 5))
    app.tabBars["styleDock"].buttons["dockStyle-library"].tap()
    XCTAssertTrue(app.navigationBars["我的风格"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.buttons["styleDetail-builtin.raw"].waitForExistence(timeout: 10))
    XCTAssertFalse(app.staticTexts["stylesError"].exists)
    capture(app, name: "style-library-local-state")
    app.tabBars["styleDock"].buttons["dockStyle-market"].tap()
    XCTAssertTrue(app.navigationBars["风格市场"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.textFields["styleMarketQuery"].exists)
    XCTAssertFalse(app.buttons["styleMarketSearch"].exists)
    app.tabBars["styleDock"].buttons["dockStyle-translation"].tap()
    XCTAssertTrue(app.navigationBars["翻译目标"].waitForExistence(timeout: 5))
    let add = app.buttons["addTranslationTarget"]
    XCTAssertTrue(add.exists)
    add.tap()
    XCTAssertTrue(app.navigationBars["添加目标语言"].waitForExistence(timeout: 5))
    app.buttons["取消"].tap()
    app.tabBars["styleDock"].buttons["dockStyle-library"].tap()
    app.tabBars["primaryDock"].buttons["词典"].tap()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let account = app.buttons["openAccountSettings"]
    show(account, in: app)
    account.tap()
    XCTAssertTrue(app.navigationBars["我的主页"].waitForExistence(timeout: 5))
    let ready = NSPredicate { _, _ in
      app.staticTexts["accountSignedOut"].exists || app.staticTexts["accountUnverified"].exists || app.staticTexts["accountVerifiedLogin"].exists
    }
    XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: ready, object: app)], timeout: 10), .completed)
    XCTAssertFalse(app.staticTexts["accountUserCode"].exists, "Opening settings must not begin OAuth")
    XCTAssertFalse(app.staticTexts["accountError"].exists)
    capture(app, name: "account-local-status-no-login-request")
  }

  func testDictionaryReferenceFiltersAndCancelPreserveData() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["词典"].tap()
    for source in ["learned", "manual", "all"] {
      let filter = app.buttons["vocabularySource-\(source)"]
      XCTAssertTrue(filter.waitForExistence(timeout: 5)); filter.tap()
    }
    capture(app, name: "dictionary-video-reference-page")
    app.buttons["addVocabulary"].tap()
    XCTAssertTrue(app.textFields["vocabularyPhrase"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["saveVocabulary"].isEnabled)
    capture(app, name: "dictionary-compact-modal-empty")
    app.buttons["cancelVocabulary"].tap()
    XCTAssertTrue(app.buttons["addVocabulary"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.textFields["vocabularyPhrase"].exists)
  }

  func testTrialEditorShowsSoftwareKeyboardAfterRefocus() {
    let app = launch()
    let editor = openEditor(app)
    let visible = NSPredicate { _, _ in
      app.keyboards.firstMatch.exists || app.buttons["speakButton"].exists
    }
    for _ in 0..<3 {
      let shown = XCTNSPredicateExpectation(predicate: visible, object: app)
      XCTAssertEqual(XCTWaiter.wait(for: [shown], timeout: 6), .completed, app.debugDescription)
      XCTAssertLessThan(editor.frame.height, app.frame.height * 0.65, "The software keyboard must occupy the editor's safe area")
      app.buttons["dismissTrialKeyboard"].tap()
      editor.tap()
    }
    let reopened = XCTNSPredicateExpectation(predicate: visible, object: app)
    XCTAssertEqual(XCTWaiter.wait(for: [reopened], timeout: 6), .completed, app.debugDescription)
    capture(app, name: "software-keyboard-after-restart")
    XCTAssertEqual(app.alerts.count, 0)
  }

  func testTypingDoesNotAskForMicrophone() {
    let app = launch()
    let editor = openEditor(app)
    editor.typeText("VocaLoom 123")
    XCTAssertTrue((editor.value as? String)?.contains("VocaLoom 123") == true)
    XCTAssertEqual(app.alerts.count, 0)
    XCTAssertFalse(app.tabBars["primaryDock"].buttons["设置"].exists, "No tab bar should overlap the editor")
    capture(app, name: "native-editor-no-tab-overlap")
    app.buttons["dismissTrialKeyboard"].tap()
    app.navigationBars.buttons.firstMatch.tap()
    XCTAssertTrue(app.tabBars["primaryDock"].buttons["设置"].waitForExistence(timeout: 5))
    app.tabBars["primaryDock"].buttons["设置"].tap()
    XCTAssertTrue(app.navigationBars["设置"].waitForExistence(timeout: 5))
  }
  func testSinglePageKeyboardAtPhoneWidths() {
    let app = launch()
    installKeyboard(in: app)
    _ = openEditor(app)
    selectVocaLoom(app)
    let microphone = app.buttons["speakButton"]
    XCTAssertTrue(microphone.exists)
    XCTAssertTrue(app.buttons["keyboardDelete"].exists)
    XCTAssertTrue(app.buttons["keyboardReturn"].exists)
    XCTAssertTrue(app.buttons["keyboardStyle"].exists)
    XCTAssertFalse(app.buttons["keyboardKey-q"].exists)
    let status = app.staticTexts["keyboardVoiceStatus"].label
    XCTAssertTrue(status.contains("完全访问") || status.contains("Full Access"), status)
    capture(app, name: "voice-keyboard-portrait")
    XCUIDevice.shared.orientation = .landscapeLeft
    XCTAssertTrue(microphone.waitForExistence(timeout: 8))
    let toolbar = ["keyboardGlobe", "keyboardStyle", "keyboardVoiceOptions", "keyboardDelete", "keyboardReturn"]
      .map { app.buttons[$0] }.filter(\.exists)
      .reduce(CGRect.null) { $0.union($1.frame) }
    XCTAssertLessThanOrEqual(toolbar.width, 520)
    capture(app, name: "voice-keyboard-landscape")
  }

  func testKeyboardClipboardCapturesAndInsertsOriginalText() {
    let app = launch()
    installKeyboard(in: app, fullAccess: true)
    let fixture = "Clipboard fixture 482716 sk-sampleValue \(UUID().uuidString)"
    UIPasteboard.general.string = fixture
    let editor = openEditor(app)
    selectVocaLoom(app)
    let history = app.buttons["keyboardClipboardHistory"]
    XCTAssertTrue(history.waitForExistence(timeout: 8))
    history.tap()
    let list = app.tables["keyboardClipboardList"]
    XCTAssertTrue(list.waitForExistence(timeout: 5))
    let paste = app.buttons["keyboardPasteHistory"]
    XCTAssertTrue(paste.waitForExistence(timeout: 5))
    paste.tap()
    let clip = list.staticTexts[fixture]
    XCTAssertTrue(clip.waitForExistence(timeout: 8))
    clip.tap()
    expectValue(fixture, on: editor)
  }

  func testKeyboardHeightPreferenceSurvivesRelaunch() {
    var app = launch()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    let slider = app.sliders["keyboardHeightSlider"]
    show(slider, in: app)
    slider.adjust(toNormalizedSliderPosition: 0)
    XCTAssertTrue(app.staticTexts["90%"].waitForExistence(timeout: 3))
    app.terminate()
    app = launch()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    show(app.sliders["keyboardHeightSlider"], in: app)
    XCTAssertTrue(app.staticTexts["90%"].waitForExistence(timeout: 3))
    app.buttons["resetKeyboardHeight"].tap()
    XCTAssertTrue(app.staticTexts["100%"].waitForExistence(timeout: 3))
    capture(app, name: "build11-height-preference")
  }
  func testPermissionCallbackDoesNotCrashOrStartRecording() {
    let app = launch()
    app.buttons["keyboardSetup"].tap()
    let allow = app.buttons["允许麦克风访问"]
    if allow.waitForExistence(timeout: 5) { allow.tap() }
    let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    var deniedNewPrompt = false
    for _ in 0..<3 {
      if system.alerts.firstMatch.waitForExistence(timeout: 1) {
        let deny = system.alerts.buttons.matching(NSPredicate(format: "label IN %@", ["不允许", "不允許", "Don't Allow"])).firstMatch
        if deny.exists { deny.tap(); deniedNewPrompt = true }
      }
      if app.alerts.buttons["暂不下载"].exists { app.alerts.buttons["暂不下载"].tap() }
    }
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 5))
    XCTAssertTrue(app.navigationBars["添加键盘"].exists)
    if deniedNewPrompt {
      XCTAssertTrue(app.buttons["openSystemSettings"].exists, "Denied authorization must offer a settings route")
    }
    XCTAssertFalse(app.staticTexts["正在录音"].exists)
    capture(app, name: "permission-callback-survived")
  }
  func testConsumerSettingsHideEngineeringDiagnostics() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["设置"].tap()
    show(app.buttons["appVersion"], in: app)
    XCTAssertFalse(app.buttons["openDiagnostics"].exists)
    XCTAssertFalse(app.buttons["收集接口诊断（不启动小窗）"].exists)
    XCTAssertEqual(app.alerts.count, 0)
  }

  func testDockRoundTripsAndStyleCardsStayResponsive() {
    let app = launch()
    for index in 0..<12 {
      app.tabBars["styleDock"].buttons["dockStyles"].tap()
      let library = app.tabBars["styleDock"].buttons["dockStyle-library"]
      XCTAssertTrue(library.waitForExistence(timeout: 3))
      library.tap()
      let detail = app.buttons["styleDetail-builtin.raw"]
      XCTAssertTrue(detail.waitForExistence(timeout: 5))
      XCTAssertFalse(app.buttons["styleManage-builtin.raw"].exists)
      let use = app.buttons["styleUse-builtin.raw"]
      XCTAssertTrue(use.exists)
      XCTAssertTrue(["使用此风格", "当前使用"].contains(use.label))
      if index == 0 { capture(app, name: "consumer-style-cards") }
      detail.tap()
      XCTAssertTrue(app.navigationBars["风格详情"].waitForExistence(timeout: 3))
      XCTAssertTrue(app.buttons["styleActivate-builtin.raw"].exists)
      app.navigationBars.buttons.firstMatch.tap()
      app.tabBars["styleDock"].buttons["dockStyle-translation"].tap()
      XCTAssertTrue(app.buttons["addTranslationTarget"].waitForExistence(timeout: 3))
      app.tabBars["primaryDock"].buttons["词典"].tap()
      XCTAssertTrue(app.buttons["searchVocabulary"].waitForExistence(timeout: 3))
      XCTAssertTrue(app.tabBars["primaryDock"].buttons["概览"].exists)
      XCTAssertTrue(app.tabBars["primaryDock"].buttons["历史"].exists)
      XCTAssertTrue(app.tabBars["primaryDock"].buttons["设置"].exists)
      XCTAssertTrue(app.tabBars["primaryDock"].buttons["词典"].isSelected)
    }
    capture(app, name: "consumer-dock-restored-dictionary")
    app.tabBars["primaryDock"].buttons["设置"].tap()
    XCTAssertTrue(app.buttons["openAccountSettings"].waitForExistence(timeout: 3))
    capture(app, name: "consumer-settings-profile")
  }
  func testNativeDockPressDragAndBottomActions() {
    let app = launch()
    let home = app.tabBars["primaryDock"].buttons["概览"]
    let settings = app.tabBars["primaryDock"].buttons["设置"]
    XCTAssertTrue(home.waitForExistence(timeout: 5))
    home.press(forDuration: 0.6, thenDragTo: settings)
    XCTAssertTrue(app.navigationBars["设置"].waitForExistence(timeout: 4))
    let version = app.buttons["appVersion"]
    show(version, in: app)
    XCTAssertTrue(version.isHittable)
    XCTAssertLessThan(version.frame.maxY, settings.frame.minY, "Version must be fully above the dock")
    version.tap(); version.tap(); version.tap()
    XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 3))
    XCTAssertTrue(["开启开发者模式？", "退出开发者模式？"].contains(app.alerts.firstMatch.label))
    app.alerts.buttons["取消"].tap()
    capture(app, name: "settings-bottom-fully-reachable")
    app.tabBars["styleDock"].buttons["dockStyles"].tap()
    let mine = app.tabBars["styleDock"].buttons["dockStyle-library"]
    let translation = app.tabBars["styleDock"].buttons["dockStyle-translation"]
    XCTAssertTrue(mine.waitForExistence(timeout: 5))
    capture(app, name: "style-dock-first-expansion")
    mine.press(forDuration: 0.6, thenDragTo: translation)
    XCTAssertTrue(app.navigationBars["翻译目标"].waitForExistence(timeout: 4))
    translation.press(forDuration: 0.6, thenDragTo: mine)
    XCTAssertTrue(app.navigationBars["我的风格"].waitForExistence(timeout: 4))
    app.buttons["styleDetail-builtin.raw"].tap()
    let use = app.buttons["styleActivate-builtin.raw"]
    XCTAssertTrue(use.waitForExistence(timeout: 5))
    XCTAssertLessThan(use.frame.maxY, mine.frame.minY, "Style action must never sit under the dock")
    capture(app, name: "style-action-above-dock")
    app.tabBars["primaryDock"].buttons["词典"].tap()
    app.tabBars["primaryDock"].buttons["历史"].tap()
    capture(app, name: "main-dock-restored-titles")
  }

  func testStyleCanBeSelectedDirectlyOnItsCard() throws {
    let app = launch()
    app.tabBars["styleDock"].buttons["dockStyles"].tap()
    let cards = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "styleUse-"))
    let current = cards.matching(NSPredicate(format: "label == %@", "当前使用")).firstMatch
    XCTAssertTrue(current.waitForExistence(timeout: 6))
    let originalID = current.identifier
    let target = try XCTUnwrap(cards.allElementsBoundByIndex.first { $0.isHittable && $0.isEnabled })
    let targetID = target.identifier
    target.tap()
    let changed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "当前使用"), object: app.buttons[targetID])
    let result = XCTWaiter.wait(for: [changed], timeout: 8)
    capture(app, name: "style-card-direct-selection")
    let original = app.buttons[originalID]
    if original.exists && original.isEnabled { original.tap() }
    let restored = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "当前使用"), object: original)
    XCTAssertEqual(XCTWaiter.wait(for: [restored], timeout: 8), .completed)
    XCTAssertEqual(result, .completed)
  }

  func testSearchSurfacesFilterAndDictionaryCollapses() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["dockTab-3"].tap()
    XCTAssertTrue(app.buttons["vocabularySource-learned"].waitForExistence(timeout: 5))
    app.buttons["searchVocabulary"].firstMatch.tap()
    let dictionary = app.textFields["vocabularySearch"]
    XCTAssertTrue(dictionary.waitForExistence(timeout: 5))
    dictionary.typeText("zzzznoentry")
    XCTAssertTrue(app.staticTexts["没有匹配的词条"].waitForExistence(timeout: 5))
    capture(app, name: "dictionary-native-search-single-surface")
    app.buttons["searchVocabulary"].firstMatch.tap()
    XCTAssertFalse(dictionary.exists)
    XCTAssertTrue(app.buttons["vocabularySource-learned"].exists)
    capture(app, name: "dictionary-reference-filters-restored")
    app.tabBars["styleDock"].buttons["dockStyles"].tap()
    let styles = app.textFields["installedStyleQuery"]
    XCTAssertTrue(styles.waitForExistence(timeout: 5))
    styles.tap(); styles.typeText("zzzznostyle")
    XCTAssertTrue(app.staticTexts["没有匹配的风格，试试其他关键词。"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["styleDetail-builtin.raw"].exists)
    styles.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 11) + "\n")
    XCTAssertTrue(app.buttons["styleDetail-builtin.raw"].waitForExistence(timeout: 5))
    capture(app, name: "styles-native-search-single-surface")
    app.tabBars["primaryDock"].buttons["dockTab-3"].firstMatch.tap()
    app.tabBars["primaryDock"].buttons["历史"].firstMatch.tap()
    let history = app.textFields["historySearch"]
    XCTAssertTrue(history.waitForExistence(timeout: 5))
    history.tap(); history.typeText("zzzznohistory\n")
    XCTAssertTrue(app.staticTexts["没有匹配的记录"].waitForExistence(timeout: 5))
    app.switches["historyDateFilter"].tap()
    XCTAssertEqual(app.datePickers.count, 2)
    capture(app, name: "history-text-and-date-search")
    app.tabBars["primaryDock"].buttons["设置"].firstMatch.tap()
    let settings = app.textFields["settingsSearch"]
    XCTAssertTrue(settings.waitForExistence(timeout: 5))
    settings.tap(); settings.typeText("privacy\n")
    XCTAssertTrue(app.buttons["openHelp"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["openAccountSettings"].exists)
    capture(app, name: "settings-search-results")
  }

  /// Synthetic completed transcript, real shared mailbox and real keyboard.
  /// No test-only behavior is compiled into the application or extension.
  func testReturnedVoiceAutomaticallyInsertsIntoCurrentInputExactlyOnce() throws {
    try verifyAutomaticInsertion(install: true)
  }
  func testAutoInsertionWithInstalledKeyboard() throws {
    try verifyAutomaticInsertion(install: false)
  }
  private func verifyAutomaticInsertion(install: Bool) throws {
    let main = XCUIApplication()
    if install {
      main.launch()
      installKeyboard(in: main, fullAccess: true)
    }
    main.terminate()
    let app = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    // Xcode may reinstall the extension while Safari retains a remote keyboard
    // view from the previous run. Start a fresh host connection for this test.
    app.terminate()
    app.activate()
    let editor = app.textViews["Routing test input"]
    XCTAssertTrue(editor.waitForExistence(timeout: 10))
    app.buttons["Place test cursor"].tap()
    XCTAssertTrue(app.staticTexts["Cursor: 7-7"].waitForExistence(timeout: 5))
    selectVocaLoom(app)
    // XCTest's prebuilt Simulator runner does not inherit the test bundle's
    // simulated App Group entitlement. The harness supplies the installed
    // application's real shared-container path via simctl for this fixture.
    let group: URL
    #if targetEnvironment(simulator)
    if let path = ProcessInfo.processInfo.environment["OPENLESS_TEST_SHARED_CONTAINER"], !path.isEmpty {
      group = URL(fileURLWithPath: path, isDirectory: true)
    } else {
      group = try XCTUnwrap(FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.com.vocaloom.ios"))
    }
    #else
    group = try XCTUnwrap(FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.com.vocaloom.ios"))
    #endif
    let mailbox = try Mailbox(url: group.appendingPathComponent("ipc/mailbox.sqlite"))
    let oldTarget = InputTarget(keyboardID: UUID(), documentID: UUID(), revision: 999)
    let text = "自动输入验证"
    let expected = "prefix " + text + "suffix"
    var result = HostVoiceActivation(target: oldTarget, language: .chinese, startOnOpen: true)
    try mailbox.requestHostVoice(result, replacingUnresponsiveHost: true)
    result.phase = .ready; result.text = text
    try mailbox.updateHostVoice(result)
    CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(rawValue: "group.com.vocaloom.ios.state.v2" as CFString), nil, nil, true)
    expectValue(expected, on: editor)
    XCTAssertFalse(app.buttons["确认插入这里"].exists)
    XCTAssertFalse(app.staticTexts["输入位置已变化，请确认插入当前输入框。"].exists)
    let consumed = try XCTUnwrap(mailbox.value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey))
    XCTAssertEqual(consumed.phase, .consumed)
    let insertionID = try XCTUnwrap(consumed.insertionID)
    XCTAssertEqual(try mailbox.insertion(insertionID)?.state, .submitted)
    for _ in 0..<3 { CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(rawValue: "group.com.vocaloom.ios.state.v2" as CFString), nil, nil, true) }
    app.buttons.matching(NSPredicate(format: "label IN %@", ["完成", "Done"])).firstMatch.tap()
    editor.tap()
    selectVocaLoom(app)
    expectValue(expected, on: editor)
    capture(app, name: "voice-result-auto-insert-no-confirmation-no-replay")
    app.buttons.matching(NSPredicate(format: "label IN %@", ["完成", "Done"])).firstMatch.tap()
    var delayed = HostVoiceActivation(target: nil, language: .chinese, startOnOpen: true)
    try mailbox.requestHostVoice(delayed)
    delayed.phase = .ready; delayed.text = "再次输入"
    try mailbox.updateHostVoice(delayed)
    CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(rawValue: "group.com.vocaloom.ios.state.v2" as CFString), nil, nil, true)
    Thread.sleep(forTimeInterval: 0.5)
    XCTAssertEqual(try mailbox.value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey)?.phase, .ready)
    expectValue(expected, on: editor)
    editor.tap()
    selectVocaLoom(app)
    let inserted = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value CONTAINS %@", "再次输入"), object: editor)
    XCTAssertEqual(XCTWaiter.wait(for: [inserted], timeout: 5), .completed)
    let finalText = try XCTUnwrap(editor.value as? String)
    XCTAssertEqual(finalText.components(separatedBy: "再次输入").count, 2)
    XCTAssertEqual(finalText.replacingOccurrences(of: "再次输入", with: ""), expected)
    capture(app, name: "voice-result-waits-for-input-and-inserts-on-reattach")
  }

  /// Real keyboard -> cold host -> automatic capture -> original Safari field.
  /// The local textarea fixture is served at localhost:8765 with microphone
  /// permission granted on this test simulator before launch.
  func testKeyboardColdVoiceAutomaticallyReturnsAndKeepsInputPosition() {
    verifyColdVoiceReturn(install: true)
  }
  func testColdVoiceReturnWithInstalledKeyboard() {
    verifyColdVoiceReturn(install: false)
  }
  /// Requires the installed OpenLess keyboard with Full Access, microphone
  /// permission and prepared ASR assets. Safari must already display the real
  /// localhost:8765 textarea fixture. No application/extension test hooks are used.
  /// Simulator runners without App Group access also need OPENLESS_TEST_SHARED_CONTAINER.
  func testKeyboardVoiceSurvivesDismissalAndReopening() {
    executionTimeAllowance = 300
    let app = launch()
    defer { app.terminate() }
    app.tabBars["primaryDock"].buttons["概览"].tap()
    let session = app.buttons["toggleKeyboardVoice"]
    XCTAssertTrue(session.waitForExistence(timeout: 15))
    let enabled = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: session)
    XCTAssertEqual(XCTWaiter.wait(for: [enabled], timeout: 20), .completed)
    // Preparation arms the independent output session without starting capture.
    // All recordings below originate in the real Safari keyboard extension.
    session.tap()
    XCTAssertTrue(session.waitForExistence(timeout: 60), app.debugDescription)
    let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS %@", "结束键盘语音会话"), object: session)
    XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed, app.debugDescription)
    capture(app, name: "keyboard-reopening-output-session-armed")

    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    // Discard a remote keyboard view retained across an extension reinstall.
    safari.terminate()
    safari.activate()
    XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 10))
    let editor = safari.textViews["Routing test input"]
    XCTAssertTrue(editor.waitForExistence(timeout: 15), safari.debugDescription)
    // Safari can restore DOM focus without presenting the software keyboard.
    // A real field tap establishes UIKit focus before positioning the caret.
    editor.tap()
    safari.buttons["Place test cursor"].tap()
    XCTAssertTrue(safari.staticTexts["Cursor: 7-7"].waitForExistence(timeout: 5), safari.debugDescription)
    selectVocaLoom(safari)
    XCTAssertTrue(safari.buttons["speakButton"].waitForExistence(timeout: 10), safari.debugDescription)
    do { try verifyVoiceReopening(in: safari, host: app, editor: editor) }
    catch { XCTFail("Keyboard reopening regression failed: \(error)") }
  }
  private func verifyColdVoiceReturn(install: Bool) {
    let app = install ? launch() : XCUIApplication()
    if install { installKeyboard(in: app, fullAccess: true) }
    app.terminate()
    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    safari.terminate()
    safari.activate()
    let editor = safari.textViews["Routing test input"]
    XCTAssertTrue(editor.waitForExistence(timeout: 15), safari.debugDescription)
    editor.tap()
    safari.buttons["Place test cursor"].tap()
    XCTAssertTrue(safari.staticTexts["Cursor: 7-7"].waitForExistence(timeout: 5), safari.debugDescription)
    selectVocaLoom(safari)
    let speak = safari.buttons["speakButton"]
    XCTAssertTrue(speak.waitForExistence(timeout: 8))
    XCTAssertTrue(safari.staticTexts["Cursor: 7-7"].exists, "The starting caret must be known before the handoff.")
    speak.tap()
    let recording = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "结束录音"), object: speak)
    XCTAssertEqual(XCTWaiter.wait(for: [recording], timeout: 90), .completed,
      "One keyboard tap must start capture and return without a second start tap.\n" + safari.debugDescription)
    guard let mailbox = try? voiceMailbox(),
      let started = try? mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey),
      let sessionID = started.sessionID else {
      XCTFail("The cold recording must publish a real shared session.")
      return
    }
    // The remote keyboard can receive real PCM and update its label before the
    // foreground return animation finishes. Require the completed handoff too.
    var handoffStates: [String] = []
    let returned = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
      let sourceState = safari.state
      let hostState = app.state
      let snapshot = try? mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey)
      handoffStates.append("Safari=\(sourceState.rawValue) OpenLess=\(hostState.rawValue) fresh=\(snapshot?.isFresh() == true) foreground=\(snapshot?.inForeground == true) capture=\(snapshot?.captureReady == true)")
      return sourceState == .runningForeground && hostState == .runningBackground &&
        snapshot?.isFresh() == true && snapshot?.sessionID == sessionID &&
        snapshot?.inForeground == false && snapshot?.captureReady == true
    }, object: nil)
    XCTAssertEqual(XCTWaiter.wait(for: [returned], timeout: 5), .completed,
      "The source app must finish returning while the same recording runs in the background.\n" +
        handoffStates.joined(separator: "\n"))
    XCTAssertEqual(safari.state, .runningForeground)
    XCTAssertEqual(app.state, .runningBackground)
    capture(safari, name: "cold-voice-auto-return-original-field")
    Thread.sleep(forTimeInterval: 1)
    let stable = try? mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey)
    XCTAssertTrue(stable?.isFresh() == true && stable?.sessionID == sessionID &&
      stable?.captureReady == true && stable?.inForeground == false,
      "The same real recording must remain active after the return animation.")
    safari.buttons["取消录音"].tap()
    for attempt in 1...2 {
      let idle = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "点击说话"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [idle], timeout: 20), .completed, safari.debugDescription)
      Thread.sleep(forTimeInterval: 4)
      speak.tap()
      let active = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "结束录音"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [active], timeout: 10), .completed, safari.debugDescription)
      for _ in 0..<3 {
        XCTAssertEqual(safari.state, .runningForeground)
        XCTAssertNotEqual(app.state, .runningForeground)
        Thread.sleep(forTimeInterval: 1)
      }
      capture(safari, name: "warm-voice-no-jump-\(attempt)")
      safari.buttons["取消录音"].tap()
    }
    let idle = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "点击说话"), object: speak)
    XCTAssertEqual(XCTWaiter.wait(for: [idle], timeout: 20), .completed)
    // Do not tap the textarea again: typing must use the preserved caret.
    safari.buttons["keyboardGlobe"].tap()
    editor.typeText("x")
    expectValue("prefix xsuffix", on: editor)
    capture(safari, name: "auto-return-caret-preserved")
    app.terminate()
  }

  private func voiceMailbox() throws -> Mailbox {
    let group: URL
    #if targetEnvironment(simulator)
    if let path = ProcessInfo.processInfo.environment["OPENLESS_TEST_SHARED_CONTAINER"], !path.isEmpty {
      group = URL(fileURLWithPath: path, isDirectory: true)
    } else {
      group = try XCTUnwrap(FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.com.vocaloom.ios"))
    }
    #else
    group = try XCTUnwrap(FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.com.vocaloom.ios"))
    #endif
    return try Mailbox(url: group.appendingPathComponent("ipc/mailbox.sqlite"))
  }
  private func verifyVoiceReopening(in safari: XCUIApplication, host app: XCUIApplication,
    editor: XCUIElement) throws {
    let mailbox = try voiceMailbox()
    let speak = safari.buttons["speakButton"]

    func assertForeground() {
      XCTAssertEqual(safari.state, .runningForeground, "Reopening must keep Safari in front.")
      XCTAssertNotEqual(app.state, .runningForeground, "A warm keyboard recording must not reopen OpenLess.")
    }
    func waitFor(_ label: String, timeout: TimeInterval = 30) {
      let deadline = ProcessInfo.processInfo.systemUptime + timeout
      while ProcessInfo.processInfo.systemUptime < deadline {
        assertForeground()
        if speak.exists && speak.label == label { return }
        Thread.sleep(forTimeInterval: 0.25)
      }
      XCTFail("Expected voice control '\(label)' after reopening.\n" + safari.debugDescription)
    }
    func waitWhileHidden(_ seconds: Int) {
      for _ in 0..<seconds {
        assertForeground()
        XCTAssertFalse(speak.exists, "The keyboard must remain dismissed during the idle interval.")
        Thread.sleep(forTimeInterval: 1)
      }
      assertForeground()
    }
    func dismissKeyboard() {
      let dismiss = safari.buttons.matching(NSPredicate(format: "label IN %@", ["完成", "Done"])).firstMatch
      XCTAssertTrue(dismiss.waitForExistence(timeout: 3), safari.debugDescription)
      XCTAssertTrue(dismiss.isHittable, safari.debugDescription)
      dismiss.tap()
      let hidden = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [hidden], timeout: 5), .completed, safari.debugDescription)
      assertForeground()
    }
    func reopenKeyboard() {
      assertForeground()
      editor.tap()
      selectVocaLoom(safari)
      XCTAssertTrue(speak.waitForExistence(timeout: 8), safari.debugDescription)
      assertForeground()
    }
    func startWarmRecording(_ checkpoint: String) throws -> UUID {
      speak.tap()
      waitFor("结束录音")
      let snapshot = try XCTUnwrap(mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey))
      XCTAssertTrue(snapshot.isFresh())
      XCTAssertTrue(snapshot.captureReady, "The recording label must correspond to real captured audio.")
      XCTAssertEqual(snapshot.phase, .recording)
      XCTAssertFalse(snapshot.inForeground)
      let session = try XCTUnwrap(snapshot.sessionID)
      capture(safari, name: checkpoint)
      return session
    }

    waitFor("点击说话")
    var lastSession: UUID?
    for iteration in 1...2 {
      let recognitionDeadline = ProcessInfo.processInfo.systemUptime + 30
      var recognitionReady = false
      while ProcessInfo.processInfo.systemUptime < recognitionDeadline {
        assertForeground()
        if let snapshot = try mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey),
          snapshot.isFresh(), snapshot.canStart, snapshot.backgroundReady,
          snapshot.capabilities?.sourceLanguage == SpeechRecognitionDefaults.automaticMixedLanguage {
          recognitionReady = true
          break
        }
        Thread.sleep(forTimeInterval: 0.25)
      }
      XCTAssertTrue(recognitionReady, "Reusing the keyboard must keep automatic mixed-language ASR ready.")
      let session = try startWarmRecording("keyboard-recording-repeat-\(iteration)")
      XCTAssertNotEqual(session, lastSession)
      lastSession = session
      safari.buttons["取消录音"].tap()
      waitFor("点击说话")
    }
    for seconds in [5, 30] {
      dismissKeyboard()
      waitWhileHidden(seconds)
      reopenKeyboard()
      // Tap immediately after reattachment; readiness must be recovered by the
      // explicit request even when the displayed snapshot has not caught up.
      let session = try startWarmRecording("keyboard-recording-after-hidden-\(seconds)s")
      XCTAssertNotEqual(session, lastSession)
      lastSession = session
      safari.buttons["取消录音"].tap()
      waitFor("点击说话")
    }

    // This direct keyboard session must stop when its input destination hides.
    // Read only the real published state; never synthesize recognition output.
    let hiddenSession = try startWarmRecording("keyboard-recording-before-dismissal")
    dismissKeyboard()
    let stopDeadline = ProcessInfo.processInfo.systemUptime + 30
    var stopped = false
    while ProcessInfo.processInfo.systemUptime < stopDeadline {
      assertForeground()
      XCTAssertFalse(speak.exists)
      if let snapshot = try mailbox.value(VoiceSnapshot.self, for: SharedContract.snapshotKey),
        snapshot.isFresh(), snapshot.sessionID == hiddenSession, !snapshot.captureReady,
        [.processing, .done, .cancelled, .error].contains(snapshot.phase) {
        stopped = true
        break
      }
      Thread.sleep(forTimeInterval: 0.25)
    }
    XCTAssertTrue(stopped, "Dismissing a direct keyboard recording must stop microphone capture.")
    capture(safari, name: "keyboard-hidden-after-capture-stopped")
    reopenKeyboard()
    // The previous ASR request may still be processing. A new tap waits for it
    // without a foreground handoff, then starts a distinct real recording.
    let resumedSession = try startWarmRecording("keyboard-recording-after-active-dismissal")
    XCTAssertNotEqual(resumedSession, hiddenSession)
    safari.buttons["取消录音"].tap()
    waitFor("点击说话")
  }

  /// Uses the existing simulator's enabled keyboard/mic grant and the local
  /// textarea fixture served at localhost:8765. No settings are reset.
  func testKeyboardVoiceStartsTwiceWithoutForegroundJump() {
    let app = launch()
    app.tabBars["primaryDock"].buttons["概览"].tap()
    let session = app.buttons["toggleKeyboardVoice"]
    XCTAssertTrue(session.waitForExistence(timeout: 15))
    let enabled = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: session)
    XCTAssertEqual(XCTWaiter.wait(for: [enabled], timeout: 20), .completed)
    session.tap()
    XCTAssertTrue(session.waitForExistence(timeout: 60), app.debugDescription)
    let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS %@", "结束键盘语音会话"), object: session)
    XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 10), .completed, app.debugDescription)
    capture(app, name: "keyboard-session-armed-without-recording")
    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    safari.activate()
    XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 10))
    let editor = safari.textViews["Routing test input"]
    XCTAssertTrue(editor.waitForExistence(timeout: 15), safari.debugDescription)
    editor.tap()
    selectVocaLoom(safari)
    let speak = safari.buttons["speakButton"]
    XCTAssertTrue(speak.waitForExistence(timeout: 10), safari.debugDescription)
    for index in 1...2 {
      let idle = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "点击说话"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [idle], timeout: 15), .completed, safari.debugDescription)
      speak.tap()
      let recording = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "结束录音"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [recording], timeout: 8), .completed, safari.debugDescription)
      for _ in 0..<3 {
        XCTAssertEqual(safari.state, .runningForeground)
        XCTAssertNotEqual(app.state, .runningForeground)
        Thread.sleep(forTimeInterval: 1)
      }
      capture(safari, name: "keyboard-background-recording-\(index)")
      speak.tap()
      let stopped = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "点击说话"), object: speak)
      XCTAssertEqual(XCTWaiter.wait(for: [stopped], timeout: 30), .completed, safari.debugDescription)
      XCTAssertEqual(safari.state, .runningForeground)
      XCTAssertNotEqual(app.state, .runningForeground)
      capture(safari, name: "keyboard-background-stopped-\(index)")
      Thread.sleep(forTimeInterval: 5)
    }
    app.activate()
    XCTAssertTrue(session.waitForExistence(timeout: 10))
    session.tap()
    let ended = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", "启用键盘语音"), object: session)
    XCTAssertEqual(XCTWaiter.wait(for: [ended], timeout: 5), .completed)
  }

}
