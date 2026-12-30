import OpenLessShared
import UIKit

final class KeyboardViewController: UIInputViewController {
  private let keyboardID = UUID()
  private var revision: UInt64 = 0
  private var lastDocumentID: UUID?
  private var preferences = KeyboardPreferences()
  private var deferredPreferences: KeyboardPreferences?
  private var mailbox: Mailbox?
  private var lastFullAccess: Bool?
  private var connectionRetryAfter = Date.distantPast
  private var observer: MailboxObserver?
  private var snapshot: VoiceSnapshot = {
    var unavailable = VoiceSnapshot(hostEpoch: UUID())
    unavailable.updatedAt = .distantPast
    unavailable.inForeground = false
    return unavailable
  }()
  private let urlBridge = KeyboardOpenURLBridge()
  private var cachedConfiguredCapabilities: KeyboardVoiceCapabilities?
  private var selfEditing = false
  private var activeClient: UUID?
  private var voiceProgress = KeyboardVoiceProgress()
  private var activeTarget: InputTarget?
  private var localPhase: VoicePhase = .inactive {
    didSet {
      if localPhase == .error && oldValue != .error { voiceFailureFeedback() }
    }
  }
  private var pendingStart: UUID?
  private var startHandshake: KeyboardStartHandshake?
  private var activeStart: KeyboardVoiceStart?
  private var activeHostEpoch: UUID?
  private var activeTranslationTitle: String?
  private var selectedStyleID = KeyboardStyleSelection.load() {
    didSet { KeyboardStyleSelection.save(selectedStyleID) }
  }
  private var styleMenuCapabilities: KeyboardVoiceCapabilities?
  private var styleMenuSelection: String?
  private var styleMenuAppSelection: String?
  private var styleMenuLanguage: InterfaceLanguage?
  private var pendingGeneratedPreview: KeyboardGeneratedPreview?
  private var returnedHostActivation: HostVoiceActivation?
  private var liveHostActivation: HostVoiceActivation?
  // Frozen when attaching. A transient mailbox miss must not turn a host
  // recording into a direct keyboard session for lifecycle cancellation.
  private var activeHostActivationID: UUID?
  private var ignoredHostActivationID: UUID?
  private var keyboardIsVisible = false
  private var returnedInsertionScheduled = false
  private var deliveringReturnedInsertion = false
  private struct HandoffInputAnchor {
    let target: InputTarget
    let before: String?
    let after: String?
    let selection: String?
  }
  private var handoffInputAnchor: HandoffInputAnchor?
  private var foregroundHandoffID: UUID?
  private var confirmedPreviewID: UUID?
  private let styleButton = UIButton(type: .system)
  private let proposalButton = UIButton(type: .system)
  private let undoButton = UIButton(type: .system)
  private var undoRecord: KeyboardUndoRecord?
  private var interfacePreferences = SharedInterfacePreferences()
  private var requestTimeout: Timer?
  private var heartbeat: Timer?
  private var idleHeartbeat: Timer?
  private var startAcknowledgementDeadline: Date?
  private var deleteTimer: Timer?
  private var deleteDocumentID: UUID?
  private enum DeleteTiming {
    static let delay: TimeInterval = 0.38
    static let interval: TimeInterval = 0.07
  }
  private var contextContinuity = KeyboardContextContinuity()
  private var cursorCapture: KeyboardCursorContext?
  private var returnEditTracker = ReturnEditAnchorTracker()
  private var returnedEdit: ReturnEdit?
  private var learningSession: UUID?
  private var learningReceiver: VolatileKeyboardContext.Receiver<VolatileKeyboardContext.LearningReply>?
  private var pendingLearningReply: VolatileKeyboardContext.LearningReply?
  private var capsuleExpiry: Task<Void, Never>?
  private let learnedCapsule = UIStackView()
  private let learningFeedback = UISelectionFeedbackGenerator()
  private var automaticStart = false
  private var automaticStartDocument: UUID?
  private var notice: String?
  private var viewHeight: NSLayoutConstraint?
  private let root = UIStackView()
  private let toolbar = UIStackView()
  private let secondaryToolbar = UIStackView()
  private var hasSecondToolRow = false
  private var showsToolTitles = false
  private let speak = SpeakButton()
  private let status = UILabel()
  private let directActions = UIStackView()
  private let directAuthorizationButton = UIButton(type: .system)
  private let directCompatibilityButton = UIButton(type: .system)
  private let clipboardAccessory = UIStackView()
  private let clipboardButton = UIButton(type: .system)
  private let clipboardPaste = KeyboardPasteControl(images: false)
  private let clipboardChip = UIButton(type: .system)
  private let clipboardPanel = KeyboardClipboardPanel()
  private var clipboardPreferences = ClipboardHistorySettings()
  private var attachedClipboard: String?
  private var compatibilityClipboard: String?
  private var clipboardChangeCount: Int?
  private let globe = UIButton(type: .system)
  private let voiceReturn = UIButton(type: .system)
  private let voiceDelete = VoiceDeleteButton()
  private let cancelButton = UIButton(type: .system)
  private let optionsButton = UIButton(type: .system)
  private let previewPanel = UIStackView()
  private let previewText = UITextView()
  private let insertPreview = UIButton(type: .system)
  private let voiceStartFeedback = UIImpactFeedbackGenerator(style: .heavy)
  private let voiceStopFeedback = UIImpactFeedbackGenerator(style: .medium)
  private let voiceErrorFeedback = UINotificationFeedbackGenerator()
  private var uiText: InterfaceLocalizer { InterfaceLocalizer(language: interfacePreferences.language) }

  private struct DirectSession {
    let id: UUID
    let target: InputTarget
    let intent: KeyboardVoiceIntent
    let configuration: KeyboardDictationConfiguration
    let credentials: KeyboardDictationCredentials
    let cursor: KeyboardCursorContext?
    let cursorSkippedReason: String?
    let clipboard: String?
    let startedAt: Date
  }
  private let diagnosticLog = DiagnosticLogStore(directory: SharedContainer.directory)
  private let directCapture = KeyboardWebAudioCapture()
  private var directConfiguration: KeyboardDictationConfiguration?
  private var directPublishStatus: KeyboardDictationPublishStatus?
  private var readerStatus: KeyboardDictationReaderStatus?
  private var readerStatusSignature: String?
  private var directMicrophoneGranted = false
  private var directSession: DirectSession?
  private var directTask: Task<Void, Never>?
  private var streamingASR: KeyboardStreamingASR?
  private var streamingPump: KeyboardStreamingPCMPump?
  private var directLevel: Float = 0
  private var directFallback: KeyboardVoiceIntent?
  private var disappearGrace: Task<Void, Never>?
  private var limitNotice: String?

  private var target: InputTarget? {
    guard let documentID = DocumentIdentity.read(from: textDocumentProxy) else { return nil }
    return InputTarget(keyboardID: keyboardID, documentID: documentID, revision: revision)
  }

  override func loadView() {
    let keyboard = UIInputView(frame: .zero, inputViewStyle: .keyboard)
    keyboard.allowsSelfSizing = true
    inputView = keyboard
  }

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .clear
    view.isOpaque = false
    setupLayout()
    urlBridge.install(in: self)
  }

  override func viewWillAppear(_ animated: Bool) {
    super.viewWillAppear(animated)
    reconnect()
  }

  override func viewDidAppear(_ animated: Bool) {
    super.viewDidAppear(animated)
    keyboardIsVisible = true
    voiceStartFeedback.prepare()
    voiceStopFeedback.prepare()
    voiceErrorFeedback.prepare()
    disappearGrace?.cancel()
    disappearGrace = nil
    readState()
    collectClipboardOnAppearance()
    ping()
    startIdleHeartbeat()
    considerAutomaticStart()
    prewarmDirectCaptureIfReady()
  }

  override func viewWillDisappear(_ animated: Bool) {
    keyboardIsVisible = false
    undoRecord = nil
    contextContinuity.reset()
    hideLearnedCapsule()
    learningSession = nil
    learningReceiver = nil
    automaticStartDocument = nil
    endDelete()
    idleHeartbeat?.invalidate()
    idleHeartbeat = nil
    observer = nil
    // Brief UIKit detaches used to cancel capture immediately. Keep a short
    // grace window so a transient hide does not drop an in-flight dictation.
    if directSession != nil || (activeClient != nil && pendingStart == nil) {
      disappearGrace?.cancel()
      disappearGrace = Task { [weak self] in
        do { try await Task.sleep(for: .seconds(KeyboardWebAudioCapture.interruptionGraceSeconds)) }
        catch { return }
        guard let self, !self.keyboardIsVisible else { return }
        if self.directSession != nil, self.localPhase == .recording || self.localPhase == .starting {
          self.finishDirect()
        } else {
          self.stopForDestinationChange()
        }
        self.directCapture.teardown()
      }
    } else {
      stopForDestinationChange()
      directCapture.teardown()
    }
    super.viewWillDisappear(animated)
  }

  override func didReceiveMemoryWarning() {
    super.didReceiveMemoryWarning()
    closeClipboard()
    if let session = directSession {
      if localPhase == .recording || localPhase == .starting {
        finishDirect()
      } else if localPhase != .processing {
        failDirect("键盘内存不足，录音已停止。", intent: session.intent)
      }
    }
  }

  override func viewDidLayoutSubviews() {
    super.viewDidLayoutSubviews()
    let width = Double(view.safeAreaLayoutGuide.layoutFrame.width)
    globe.isHidden = !needsInputModeSwitchKey
    layoutTools(width: width)
    viewHeight?.constant = CGFloat(KeyboardSizing.panelHeight(width: width, scale: preferences.keyboardScale))
      + view.safeAreaInsets.top + view.safeAreaInsets.bottom
  }

  private func layoutTools(width: Double) {
    let secondRow = KeyboardSizing.needsSecondToolRow(width: width)
    if hasSecondToolRow != secondRow {
      hasSecondToolRow = secondRow
      for (index, button) in [styleButton, optionsButton, proposalButton].enumerated() {
        (secondRow ? toolbar : secondaryToolbar).removeArrangedSubview(button)
        button.removeFromSuperview()
        if secondRow { secondaryToolbar.addArrangedSubview(button) }
        else { toolbar.insertArrangedSubview(button, at: index + 2) }
      }
    }
    secondaryToolbar.isHidden = !secondRow
    let titles = width >= 440
    if showsToolTitles != titles {
      showsToolTitles = titles
      updateReturnKey()
      styleButton.configuration?.title = titles ? styleButton.accessibilityValue : nil
    }
  }

  override func textDidChange(_ textInput: (any UITextInput)?) {
    super.textDidChange(textInput)
    changedInput()
  }

  override func selectionDidChange(_ textInput: (any UITextInput)?) {
    super.selectionDidChange(textInput)
    changedInput()
  }

  private var isSensitiveInput: Bool {
    KeyboardInputPrivacy.isSensitive(secure: textDocumentProxy.isSecureTextEntry,
      contentType: textDocumentProxy.textContentType?.rawValue)
  }

  private func changedInput() {
    guard !selfEditing else { return }
    guard let documentID = DocumentIdentity.read(from: textDocumentProxy), !isSensitiveInput else {
      endDelete()
      stopForDestinationChange()
      lastDocumentID = nil
      undoRecord = nil
      contextContinuity.reset()
      if keyboardIsVisible { returnEditTracker.reset() }
      hideLearnedCapsule()
      refreshVoice()
      return
    }
    let unchangedHandoff = handoffInputAnchor.map { anchor in
      anchor.target == target && anchor.before == textDocumentProxy.documentContextBeforeInput
        && anchor.after == textDocumentProxy.documentContextAfterInput
        && anchor.selection == textDocumentProxy.selectedText
    } ?? false
    if !unchangedHandoff {
      revision &+= 1
      handoffInputAnchor = nil
      undoRecord = nil
    }
    let newlyAttached = lastDocumentID != documentID
    if newlyAttached {
      attachedClipboard = nil
      closeClipboard()
      contextContinuity.reset()
      if lastDocumentID != nil { returnEditTracker.reset() }
      hideLearnedCapsule()
      endDelete()
      lastDocumentID = documentID
    }
    if let activeTarget, activeTarget != target { stopForDestinationChange() }
    if newlyAttached, keyboardIsVisible, pendingStart == nil {
      ping()
      considerAutomaticStart()
    }
    scheduleReturnedVoiceInsertion()
    refreshVoice()
  }

  private func considerAutomaticStart() {
    guard keyboardIsVisible, view.window != nil, let target,
      automaticStartDocument != target.documentID else { return }
    automaticStartDocument = target.documentID
    let intent = voiceIntent(.dictation)
    guard activeClient == nil, liveHostActivation == nil, returnedHostActivation == nil,
      KeyboardInputPrivacy.allowsAutomaticStart(enabled: preferences.automaticRecording,
        hasFullAccess: hasFullAccess, hasContainer: mailbox != nil,
        audioReady: (directMicrophoneGranted && directConfiguration?.allows(intent) == true)
          || (snapshot.isFresh() && snapshot.canStart && snapshot.backgroundReady),
        hasFocus: true, secure: textDocumentProxy.isSecureTextEntry,
        contentType: textDocumentProxy.textContentType?.rawValue) else { return }
    if directConfiguration?.allows(intent) == true && directMicrophoneGranted {
      startVoice(kind: .dictation, automatic: true)
    } else if let capabilities, capabilities.allows(intent) {
      beginVoice(intent: intent, capabilities: capabilities, automatic: true)
    }
  }

  private func setupLayout() {
    let safeArea = view.safeAreaLayoutGuide
    let inset = CGFloat(KeyboardSizing.horizontalInset)
    root.axis = .vertical
    root.spacing = CGFloat(KeyboardSizing.rowSpacing)
    root.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(root)
    let width = root.widthAnchor.constraint(equalTo: safeArea.widthAnchor, constant: -2 * inset)
    width.priority = .defaultHigh
    let height = view.heightAnchor.constraint(equalToConstant: CGFloat(KeyboardSizing.panelHeight(width: 390, scale: 1)))
    height.priority = .defaultHigh
    viewHeight = height
    NSLayoutConstraint.activate([
      width, height,
      root.centerXAnchor.constraint(equalTo: safeArea.centerXAnchor),
      root.widthAnchor.constraint(lessThanOrEqualToConstant: CGFloat(KeyboardSizing.maximumWidth)),
      root.leadingAnchor.constraint(greaterThanOrEqualTo: safeArea.leadingAnchor, constant: inset),
      root.trailingAnchor.constraint(lessThanOrEqualTo: safeArea.trailingAnchor, constant: -inset),
      root.topAnchor.constraint(equalTo: safeArea.topAnchor, constant: CGFloat(KeyboardSizing.verticalInset)),
      root.bottomAnchor.constraint(equalTo: safeArea.bottomAnchor, constant: -CGFloat(KeyboardSizing.verticalInset))
    ])

    let accessorySlot = UIView()
    accessorySlot.heightAnchor.constraint(equalToConstant: CGFloat(KeyboardSizing.accessoryHeight)).isActive = true
    root.addArrangedSubview(accessorySlot)
    status.font = .preferredFont(forTextStyle: .caption1)
    status.textColor = .secondaryLabel
    status.textAlignment = .center
    status.numberOfLines = 2
    status.adjustsFontSizeToFitWidth = true
    status.minimumScaleFactor = 0.75
    status.accessibilityIdentifier = "keyboardVoiceStatus"
    let statusSlot = UIView()
    statusSlot.heightAnchor.constraint(equalToConstant: CGFloat(KeyboardSizing.statusHeight)).isActive = true
    root.addArrangedSubview(statusSlot)
    fill(statusSlot, with: status)

    learnedCapsule.axis = .horizontal
    learnedCapsule.alignment = .center
    learnedCapsule.distribution = .fillEqually
    learnedCapsule.spacing = 4
    learnedCapsule.isHidden = true
    learnedCapsule.accessibilityIdentifier = "returnLearningCapsule"
    fill(accessorySlot, with: learnedCapsule)

    let recordingArea = UIView()
    root.addArrangedSubview(recordingArea)
    speak.translatesAutoresizingMaskIntoConstraints = false
    speak.swipeUpToCancel = true
    speak.onAction = { [weak self] action in self?.voiceAction(action) }
    speak.onUnavailable = { [weak self] in self?.explainVoiceAvailability() }
    recordingArea.addSubview(speak)
    NSLayoutConstraint.activate([
      speak.centerXAnchor.constraint(equalTo: recordingArea.centerXAnchor),
      speak.centerYAnchor.constraint(equalTo: recordingArea.centerYAnchor),
      speak.widthAnchor.constraint(equalToConstant: 172),
      speak.heightAnchor.constraint(equalToConstant: CGFloat(KeyboardSizing.recordingHeight))
    ])
    let recordingHeight = recordingArea.heightAnchor.constraint(greaterThanOrEqualTo: speak.heightAnchor)
    recordingHeight.priority = .defaultHigh
    recordingHeight.isActive = true

    previewPanel.axis = .vertical
    previewPanel.alignment = .fill
    previewPanel.spacing = 3
    previewPanel.translatesAutoresizingMaskIntoConstraints = false
    previewText.isEditable = false
    previewText.font = .preferredFont(forTextStyle: .footnote)
    previewText.backgroundColor = .clear
    previewText.accessibilityIdentifier = "keyboardHelpPreview"
    insertPreview.addAction(UIAction { [weak self] _ in self?.confirmHelpWriteInsertion() }, for: .touchUpInside)
    previewPanel.addArrangedSubview(previewText)
    previewPanel.addArrangedSubview(insertPreview)
    recordingArea.addSubview(previewPanel)
    NSLayoutConstraint.activate([
      previewPanel.topAnchor.constraint(equalTo: recordingArea.topAnchor),
      previewPanel.bottomAnchor.constraint(equalTo: recordingArea.bottomAnchor),
      previewPanel.leadingAnchor.constraint(equalTo: recordingArea.leadingAnchor),
      previewPanel.trailingAnchor.constraint(equalTo: recordingArea.trailingAnchor),
      insertPreview.heightAnchor.constraint(greaterThanOrEqualToConstant: CGFloat(KeyboardSizing.minimumTarget))
    ])

    directActions.distribution = .fillEqually
    directActions.isHidden = true
    for button in [directAuthorizationButton, directCompatibilityButton] {
      button.titleLabel?.font = .preferredFont(forTextStyle: .caption1)
      button.titleLabel?.adjustsFontSizeToFitWidth = true
      button.heightAnchor.constraint(greaterThanOrEqualToConstant: CGFloat(KeyboardSizing.minimumTarget)).isActive = true
      directActions.addArrangedSubview(button)
    }
    directAuthorizationButton.accessibilityIdentifier = "keyboardDirectAuthorize"
    directCompatibilityButton.accessibilityIdentifier = "keyboardDirectCompatibility"
    directAuthorizationButton.addAction(UIAction { [weak self] _ in self?.openDictationSetup() }, for: .touchUpInside)
    directCompatibilityButton.addAction(UIAction { [weak self] _ in self?.useCompatibilityVoice() }, for: .touchUpInside)
    fill(accessorySlot, with: directActions)
    setupClipboard(in: accessorySlot)

    for row in [secondaryToolbar, toolbar] {
      row.alignment = .fill
      row.spacing = CGFloat(KeyboardSizing.toolSpacing)
      let height = row.heightAnchor.constraint(equalToConstant: CGFloat(KeyboardSizing.minimumTarget))
      height.priority = UILayoutPriority(999)
      height.isActive = true
      root.addArrangedSubview(row)
    }
    secondaryToolbar.distribution = .fillEqually
    secondaryToolbar.isHidden = true

    configureTool(globe, symbol: "globe", id: "keyboardGlobe")
    configureTool(undoButton, symbol: "arrow.uturn.backward", id: "keyboardUndo")
    configureTool(voiceDelete, symbol: "delete.left", id: "keyboardDelete")
    configureTool(voiceReturn, symbol: "return", id: "keyboardReturn")
    configureTool(cancelButton, symbol: "xmark", id: "keyboardCancel")
    configureTool(optionsButton, symbol: "ellipsis", id: "keyboardVoiceOptions")
    configureTool(proposalButton, symbol: "text.badge.checkmark", id: "keyboardCorrections")
    configureTool(styleButton, symbol: "sparkles", id: "keyboardStyle")
    styleButton.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    styleButton.titleLabel?.lineBreakMode = .byTruncatingTail
    for item in [globe, undoButton, styleButton, optionsButton, proposalButton, UIView(),
      voiceDelete, voiceReturn, cancelButton] {
      toolbar.addArrangedSubview(item)
    }
    globe.addAction(UIAction { [weak self] _ in self?.advanceToNextInputMode() }, for: .touchUpInside)
    undoButton.addAction(UIAction { [weak self] _ in self?.undoLastInsertion() }, for: .touchUpInside)
    voiceDelete.onAccessibilityDelete = { [weak self] in self?.delete() }
    voiceDelete.addAction(UIAction { [weak self] _ in self?.beginDelete() }, for: .touchDown)
    voiceDelete.addAction(UIAction { [weak self] _ in self?.endDelete() },
      for: [.touchUpInside, .touchUpOutside, .touchCancel, .touchDragExit])
    voiceReturn.addAction(UIAction { [weak self] _ in self?.pressReturn() }, for: .touchUpInside)
    cancelButton.addAction(UIAction { [weak self] _ in self?.voiceAction(.cancel) }, for: .touchUpInside)
    styleButton.showsMenuAsPrimaryAction = true
    optionsButton.showsMenuAsPrimaryAction = true
    proposalButton.showsMenuAsPrimaryAction = true
    refreshVoice()
  }

  private func fill(_ container: UIView, with child: UIView) {
    child.translatesAutoresizingMaskIntoConstraints = false
    container.addSubview(child)
    NSLayoutConstraint.activate([
      child.topAnchor.constraint(equalTo: container.topAnchor),
      child.bottomAnchor.constraint(equalTo: container.bottomAnchor),
      child.leadingAnchor.constraint(equalTo: container.leadingAnchor),
      child.trailingAnchor.constraint(equalTo: container.trailingAnchor)
    ])
  }

  private func setupClipboard(in slot: UIView) {
    configureTool(clipboardButton, symbol: "list.clipboard", id: "keyboardClipboardHistory")
    clipboardButton.addAction(UIAction { [weak self] _ in self?.openClipboard() }, for: .touchUpInside)
    clipboardPaste.onPaste = { [weak self] providers in self?.captureClipboard(providers, asContext: true) }
    clipboardChip.addAction(UIAction { [weak self] _ in
      self?.attachedClipboard = nil
      self?.refreshClipboardAccessory()
    }, for: .touchUpInside)
    clipboardChip.accessibilityIdentifier = "keyboardClipboardContext"
    clipboardChip.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    clipboardAccessory.spacing = 6
    for view in [clipboardButton, clipboardPaste, clipboardChip, UIView()] {
      clipboardAccessory.addArrangedSubview(view)
    }
    fill(slot, with: clipboardAccessory)
    clipboardPanel.translatesAutoresizingMaskIntoConstraints = false
    view.addSubview(clipboardPanel)
    NSLayoutConstraint.activate([
      clipboardPanel.topAnchor.constraint(equalTo: root.topAnchor),
      clipboardPanel.bottomAnchor.constraint(equalTo: root.bottomAnchor),
      clipboardPanel.leadingAnchor.constraint(equalTo: root.leadingAnchor),
      clipboardPanel.trailingAnchor.constraint(equalTo: root.trailingAnchor)
    ])
    clipboardPanel.onClose = { [weak self] in self?.closeClipboard() }
    clipboardPanel.onImport = { [weak self] providers in self?.captureClipboard(providers, asContext: false) }
    clipboardPanel.onInsert = { [weak self] entry in self?.insertClipboardEntry(entry) }
    clipboardPanel.onContext = { [weak self] ids in self?.attachClipboard(ids) }
    clipboardPanel.onChange = { SharedContainer.post(SharedContainer.clipboardHistoryNotification) }
    clipboardPanel.isHidden = true
  }

  private var canUseClipboard: Bool {
    keyboardIsVisible && hasFullAccess && mailbox != nil && target != nil
      && textDocumentProxy.isSecureTextEntry == false && !isSensitiveInput
  }

  private func refreshClipboardAccessory() {
    clipboardAccessory.isHidden = !canUseClipboard || !directActions.isHidden || !learnedCapsule.isHidden
    clipboardButton.accessibilityLabel = uiText.text("剪贴板历史")
    clipboardButton.isEnabled = !localPhase.isBusy
    clipboardPaste.isHidden = !clipboardPreferences.contextEnabled || localPhase.isBusy
    clipboardChip.isHidden = attachedClipboard == nil || !clipboardPreferences.contextEnabled
    clipboardChip.isEnabled = !localPhase.isBusy
    if let attachedClipboard {
      var configuration = UIButton.Configuration.tinted()
      configuration.cornerStyle = .capsule
      configuration.buttonSize = .small
      configuration.title = String(attachedClipboard.split(whereSeparator: \.isNewline).first?.prefix(24) ?? "")
      configuration.image = UIImage(systemName: "xmark")
      configuration.imagePlacement = .trailing
      configuration.imagePadding = 4
      clipboardChip.configuration = configuration
      clipboardChip.accessibilityLabel = uiText.text("移除剪贴板上下文")
      clipboardChip.accessibilityValue = configuration.title
    }
  }

  private func collectClipboardOnAppearance() {
    guard canUseClipboard, clipboardPreferences.automaticallyCapture else { return }
    let pasteboard = UIPasteboard.general
    guard clipboardChangeCount != pasteboard.changeCount else { return }
    clipboardChangeCount = pasteboard.changeCount
    captureClipboard(pasteboard.itemProviders, asContext: false)
  }

  private func captureClipboard(_ providers: [NSItemProvider], asContext: Bool) {
    guard canUseClipboard, let mailbox, !asContext || clipboardPreferences.contextEnabled && !localPhase.isBusy else { return }
    let document = target?.documentID
    KeyboardPasteControl.read(providers, imageStore: asContext ? nil : mailbox) { [weak self] text, imageSaved in
      if imageSaved { SharedContainer.post(SharedContainer.clipboardHistoryNotification) }
      guard let self, self.canUseClipboard, self.target?.documentID == document else { return }
      if let text, (try? mailbox.recordClipboardText(text)) == true {
        SharedContainer.post(SharedContainer.clipboardHistoryNotification)
      }
      if asContext, let text, self.clipboardPreferences.contextEnabled, !self.localPhase.isBusy {
        self.attachedClipboard = ClipboardContextFilter.text(from: [text])
        self.refreshClipboardAccessory()
      }
      if !self.clipboardPanel.isHidden { self.clipboardPanel.reload() }
    }
  }

  private func openClipboard() {
    guard canUseClipboard, !localPhase.isBusy, let mailbox else { return }
    clipboardPanel.open(mailbox, text: uiText, allowsContext: clipboardPreferences.contextEnabled)
    root.accessibilityElementsHidden = true
  }

  private func closeClipboard() {
    clipboardPanel.close()
    root.accessibilityElementsHidden = false
  }

  private func insertClipboardEntry(_ entry: ClipboardHistoryEntry) {
    guard canUseClipboard, let mailbox else { return }
    closeClipboard()
    if let type = entry.imageType {
      guard let data = try? Data(contentsOf: mailbox.clipboardImageURL(id: entry.id), options: .mappedIfSafe) else { return }
      let pasteboard = UIPasteboard.general
      pasteboard.setData(data, forPasteboardType: type)
      clipboardChangeCount = pasteboard.changeCount
      notice = "已复制，点输入框粘贴"
      refreshVoice()
    } else if let text = try? mailbox.clipboardText(id: entry.id) {
      edit { textDocumentProxy.insertText(text) }
    }
  }

  private func attachClipboard(_ ids: [UUID]) {
    guard canUseClipboard, clipboardPreferences.contextEnabled, let mailbox else { return }
    attachedClipboard = ClipboardContextFilter.text(from: ids.lazy.compactMap { try? mailbox.clipboardText(id: $0) })
    closeClipboard()
    refreshClipboardAccessory()
  }

  private func configureTool(_ button: UIButton, symbol: String, id: String) {
    let minimum = button.widthAnchor.constraint(greaterThanOrEqualToConstant: CGFloat(KeyboardSizing.minimumTarget))
    minimum.priority = UILayoutPriority(999)
    minimum.isActive = true
    button.configuration = .plain()
    button.configuration?.image = UIImage(systemName: symbol)
    button.configuration?.imagePadding = 3
    button.configuration?.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 5, bottom: 0, trailing: 5)
    button.tintColor = .label
    button.accessibilityIdentifier = id
  }

  private func reconnect() {
    lastFullAccess = hasFullAccess
    connectionRetryAfter = Date().addingTimeInterval(5)
    mailbox = hasFullAccess ? try? SharedContainer.openMailbox() : nil
    preferences = (try? mailbox?.value(KeyboardPreferences.self, for: SharedContract.preferencesKey))
      .flatMap { $0.version == 1 ? $0 : nil } ?? KeyboardPreferences()
    observer = mailbox.map { _ in
      MailboxObserver(name: SharedContainer.stateNotification) { [weak self] in self?.readState() }
    }
    notice = nil
    updateOptionsMenu()
    readState()
    refreshVoice()
  }

  private func delete() {
    guard !localPhase.isBusy else { return }
    edit { textDocumentProxy.deleteBackward() }
    refreshVoice()
  }

  private func pressReturn() {
    guard !localPhase.isBusy, returnKeyEnabled else { return }
    edit { textDocumentProxy.insertText("\n") }
    refreshVoice()
  }

  private var returnKeyEnabled: Bool {
    guard target != nil else { return false }
    let requiresText = textDocumentProxy.returnKeyType == .send || textDocumentProxy.enablesReturnKeyAutomatically == true
    return !requiresText || textDocumentProxy.hasText
  }

  private func updateReturnKey() {
    let title: String
    switch textDocumentProxy.returnKeyType ?? .default {
    case .go: title = "前往"
    case .search: title = "搜索"
    case .send: title = "发送"
    case .done: title = "完成"
    case .next: title = "下一项"
    case .join: title = "加入"
    default: title = "换行"
    }
    voiceReturn.configuration?.title = showsToolTitles && textDocumentProxy.returnKeyType == .send ? uiText.text(title) : nil
    voiceReturn.accessibilityLabel = uiText.text(title)
    voiceReturn.isEnabled = returnKeyEnabled && !localPhase.isBusy
  }

  private func readInterfacePreferences() {
    interfacePreferences = mailbox?.interfacePreferences(hasFullAccess: hasFullAccess) ?? SharedInterfacePreferences()
    clipboardPreferences = mailbox?.clipboardHistorySettings() ?? ClipboardHistorySettings()
    if !clipboardPreferences.contextEnabled { attachedClipboard = nil }
    if !clipboardPanel.isHidden { clipboardPanel.reload() }
    speak.interfaceLanguage = interfacePreferences.language
    switch interfacePreferences.theme {
    case .system: overrideUserInterfaceStyle = .unspecified
    case .light: overrideUserInterfaceStyle = .light
    case .dark: overrideUserInterfaceStyle = .dark
    }
  }

  private func refreshVoice() {
    let directReady = directMicrophoneGranted && directConfiguration?.allows(voiceIntent(.dictation)) == true
    let hostReady = snapshot.isFresh() && snapshot.canStart && (snapshot.inForeground || snapshot.backgroundReady)
    let canStart = hasFullAccess && mailbox != nil && !isSensitiveInput && target != nil
      && (directReady || hostReady && !selectedStyleRequiresSetup)
    // The capsule needs the real terminal phase to finish only successful work.
    let phase: VoicePhase = localPhase == .inactive || localPhase == .ready
      ? (canStart ? .ready : .inactive) : localPhase
    let level = directSession != nil ? directLevel
      : (snapshot.isFresh() && snapshot.sessionID == activeClient && snapshot.captureReady ? snapshot.level : 0)
    speak.configure(phase: phase, level: level, available: canStart,
      idleLabel: selectedStyleRequiresSetup ? "设置文字模型" : "点击说话")
    speak.isHidden = pendingGeneratedPreview != nil
    previewPanel.isHidden = pendingGeneratedPreview == nil
    if let preview = pendingGeneratedPreview { previewText.text = preview.text }
    else { previewText.text = nil }
    previewText.accessibilityLabel = uiText.text("帮写结果预览")
    insertPreview.setTitle(uiText.text(confirmedPreviewID == nil ? "插入" : "正在确认…"), for: .normal)
    insertPreview.isEnabled = confirmedPreviewID == nil

    let message: String
    if hasFullAccess && mailbox == nil {
      message = uiText.text("请核对重签描述文件的 App Group 权限。") + "\n" + SharedContainer.diagnosticSummary
    }
    else if let notice { message = uiText.text(notice) }
    else if !hasFullAccess { message = uiText.text("语音需要“允许完全访问”") }
    else if isSensitiveInput { message = uiText.text("敏感输入框已停用语音。") }
    else if localPhase == .recording, activeStart?.intent.kind == .helpWrite {
      message = uiText.text("描述要写的内容\n再次点击以完成")
    } else if localPhase == .recording, let title = activeTranslationTitle { message = title }
    else if localPhase == .recording {
      message = uiText.text("再次点击以完成 · 上滑取消")
    } else if activeClient != nil && snapshot.sessionID == activeClient && !snapshot.preview.isEmpty {
      message = String(snapshot.preview.suffix(120))
    } else if localPhase == .processing {
      message = uiText.text("thinking")
    } else { message = "" }
    status.text = message
    status.isHidden = message.isEmpty || pendingGeneratedPreview != nil
    directActions.isHidden = directFallback == nil || !hasFullAccess || isSensitiveInput || localPhase.isBusy
    directAuthorizationButton.setTitle(uiText.text("前往主 App 授权"), for: .normal)
    directCompatibilityButton.setTitle(uiText.text(preferences.backgroundKeepAlive ? "使用兼容模式" : "设置兼容模式"), for: .normal)
    let busy = localPhase.isBusy
    if keyboardIsVisible, !busy { showPendingLearnedWords() }
    globe.accessibilityLabel = uiText.text("切换键盘")
    voiceDelete.accessibilityLabel = uiText.text("删除")
    undoButton.accessibilityLabel = uiText.text("撤销")
    optionsButton.accessibilityLabel = uiText.text("语音选项")
    cancelButton.accessibilityLabel = uiText.text("取消录音")
    undoButton.isHidden = busy || undoRecord?.matches(target: target,
      before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
      selection: textDocumentProxy.selectedText) != true
    voiceDelete.isHidden = busy
    voiceDelete.isEnabled = target != nil
    voiceReturn.isHidden = busy
    cancelButton.isHidden = !busy
    styleButton.isHidden = busy
    optionsButton.isHidden = busy
    if busy || !keyboardIsVisible { proposalButton.isHidden = true }
    refreshClipboardAccessory()
    updateReturnKey()
    updateStyleMenu()
    view.setNeedsLayout()
  }

  private func updateOptionsMenu() {
    let service = configuredCapabilities
    var actions: [UIMenuElement] = []
    if service?.canTranslate == true, let targets = service?.translationTargets, !targets.isEmpty {
      let preferredTarget = preferences.translationOutputLanguage ?? directConfiguration?.translationTarget
      let ordered = targets.sorted { left, right in
        left.id == preferredTarget && right.id != preferredTarget
      }
      actions.append(UIMenu(title: uiText.text("翻译"), image: UIImage(systemName: "character.bubble"),
        children: ordered.map { option in
          UIAction(title: option.title) { [weak self] _ in
            self?.startVoice(kind: .translation, targetLanguage: option.id)
          }
        }))
    }
    if service?.canHelpWrite == true {
      actions.append(UIAction(title: uiText.text("帮我写"), image: UIImage(systemName: "text.badge.plus")) {
        [weak self] _ in self?.startVoice(kind: .helpWrite)
      })
    }
    actions.append(UIAction(title: uiText.text("打开 VocaLoom"), image: UIImage(systemName: "arrow.up.right.square")) {
      [weak self] _ in self?.openApp()
    })
    optionsButton.menu = UIMenu(children: actions)
  }

  private func refreshConnectionIfNeeded(force: Bool = false) {
    let accessChanged = lastFullAccess != hasFullAccess
    let retry = hasFullAccess && mailbox == nil && (force || Date() >= connectionRetryAfter)
    guard accessChanged || retry else { return }
    if !hasFullAccess {
      stopForDestinationChange()
      snapshot = VoiceSnapshot(hostEpoch: UUID())
      snapshot.updatedAt = .distantPast
      snapshot.inForeground = false
    }
    reconnect()
    ping()
  }

  private var capabilities: KeyboardVoiceCapabilities? {
    guard hasFullAccess, snapshot.isFresh(), let value = snapshot.capabilities, value.isValid else { return nil }
    return value
  }

  private var configuredCapabilities: KeyboardVoiceCapabilities? {
    guard hasFullAccess else { return nil }
    return cachedConfiguredCapabilities
  }

  private var selectedStyleRequiresSetup: Bool {
    guard let id = selectedStyleID, let capabilities = configuredCapabilities else { return false }
    return capabilities.styleCatalog?.contains(where: { $0.id == id }) == true
      && !capabilities.styles.contains(where: { $0.id == id })
  }

  private func voiceIntent(_ kind: KeyboardVoiceIntent.Kind, targetLanguage: String? = nil) -> KeyboardVoiceIntent {
    KeyboardVoiceIntent(kind: kind, targetLanguage: targetLanguage,
      stylePackID: kind == .helpWrite ? nil : selectedStyleID ?? directConfiguration?.activeStyleID)
  }

  private func startVoice(kind: KeyboardVoiceIntent.Kind, targetLanguage: String? = nil, automatic: Bool = false) {
    guard hasFullAccess, mailbox != nil, !localPhase.isBusy, let target, !isSensitiveInput,
      keyboardIsVisible, view.window != nil, liveHostActivation == nil, returnedHostActivation == nil else {
      refreshVoice()
      return
    }
    let intent = voiceIntent(kind, targetLanguage: targetLanguage)
    if kind != .helpWrite {
      if let config = directConfiguration, config.allows(intent) {
        guard directMicrophoneGranted else {
          if !automatic { failDirect("请先在 VocaLoom 允许麦克风访问。", intent: intent) }
          return
        }
        do {
          let loaded = try KeyboardDictationKeychain().loadWithLocation(revision: config.revision)
          recordReaderStatus(configuration: .present, revision: config.revision, detail: nil,
            credentialLocation: loaded.location, credentialError: nil)
          beginDirect(intent: intent, target: target, config: config,
            credentials: loaded.credentials, automatic: automatic)
        } catch {
          recordReaderStatus(configuration: .present, revision: config.revision, detail: nil,
            credentialLocation: nil, credentialError: String(describing: error))
          if !automatic {
            failDirect(uiText.keyboardCredentialReadFailure(String(describing: error)), intent: intent)
          }
        }
      } else if !automatic {
        failDirect(KeyboardDictationReadiness.failureMessage(configuration: directConfiguration,
          publishStatus: directPublishStatus, readerStatus: readerStatus, intent: intent,
          microphoneGranted: directMicrophoneGranted, localizer: uiText)
          ?? "请先在 VocaLoom 中完成设置。", intent: intent)
      }
      return
    }
    guard configuredCapabilities?.allows(intent) == true else {
      voiceFailureFeedback()
      notice = selectedStyleRequiresSetup ? "此风格需要文字模型，请在 VocaLoom 中配置。" : "请先在 VocaLoom 中完成设置。"
      refreshVoice(); return
    }
    if let capabilities, capabilities.allows(intent), snapshot.canStart, snapshot.inForeground || snapshot.backgroundReady {
      beginVoice(intent: intent, capabilities: capabilities)
    } else {
      // A stale snapshot does not prove the host was killed. Ask the running
      // service first; only an unavailable service needs a foreground handoff.
      beginVoice(intent: intent, capabilities: configuredCapabilities)
    }
  }

  private func beginDirect(intent: KeyboardVoiceIntent, target: InputTarget,
    config: KeyboardDictationConfiguration, credentials: KeyboardDictationCredentials, automatic: Bool
  ) {
    let cursor = preferences.cursorContextEnabled && textDocumentProxy.isSecureTextEntry == false
      ? contextContinuity.capture(document: target.documentID, before: textDocumentProxy.documentContextBeforeInput,
        after: textDocumentProxy.documentContextAfterInput, uptime: ProcessInfo.processInfo.systemUptime) : nil
    let session = DirectSession(id: UUID(), target: target, intent: intent, configuration: config,
      credentials: credentials, cursor: cursor,
      cursorSkippedReason: cursor == nil
        ? (preferences.cursorContextEnabled ? "secureField" : "disabled") : nil,
      clipboard: canUseClipboard ? attachedClipboard : nil, startedAt: Date())
    directSession = session
    directFallback = nil
    self.automaticStart = automatic
    notice = nil
    activeClient = session.id
    activeTarget = target
    activeTranslationTitle = configuredCapabilities?.translationTargets.first { $0.id == intent.targetLanguage }?.title
    hideLearnedCapsule()
    localPhase = .starting
    voiceFeedback(starting: true)
    directCapture.onStarted = { [weak self] in
      guard let self, self.directSession?.id == session.id else { return }
      self.localPhase = .recording
      self.refreshVoice()
    }
    directCapture.onLevel = { [weak self] level in
      guard let self, self.directSession?.id == session.id, self.localPhase == .recording else { return }
      self.directLevel = level
      self.speak.updateRecordingLevel(level)
    }
    directCapture.onPCM = { [weak self] chunk in
      self?.streamingPump?.yield(chunk)
    }
    directCapture.onLimit = { [weak self] in
      self?.limitNotice = "已达本次键盘录音时长上限，正在识别已录内容。"
      self?.finishDirect()
    }
    directCapture.onInterrupted = { [weak self] in self?.finishDirect() }
    directCapture.onFailure = { [weak self] failure in
      guard let self, self.directSession?.id == session.id else { return }
      let message = failure == .permission ? "系统未允许键盘使用麦克风。" : "键盘无法启动或继续录音。"
      self.failDirect(message, intent: intent)
    }
    if let streaming = KeyboardStreamingASR(configuration: config, credentials: credentials) {
      streamingASR = streaming
      let pump = KeyboardStreamingPCMPump(streaming: streaming)
      streamingPump = pump
      pump.start()
    } else {
      streamingASR = nil
      streamingPump = nil
    }
    let limit = KeyboardDictationConfiguration.captureLimitSeconds(for: config.asr?.format)
    directCapture.start(in: view, limitSeconds: limit)
    refreshVoice()
  }

  private func prewarmDirectCaptureIfReady() {
    guard hasFullAccess, directMicrophoneGranted, let config = directConfiguration,
      config.asr?.isSecure == true, view.window != nil else { return }
    directCapture.prepare(in: view)
  }

  private func finishDirect() {
    guard let session = directSession, directTask == nil else { return }
    let pcm = directCapture.finish()
    let pump = streamingPump
    streamingPump = nil
    streamingASR = nil
    directCapture.onPCM = nil
    directLevel = 0
    if pcm.isEmpty {
      pump?.cancel()
      failDirect("没有收到录音，请重试。", intent: session.intent)
      return
    }
    voiceFeedback(starting: false)
    localPhase = .processing
    if let limitNotice {
      notice = limitNotice
      self.limitNotice = nil
    }
    refreshVoice()
    let trace = KeyboardCloudDictationTrace()
    directTask = Task { [weak self] in
      do {
        let streamed = await pump?.finish()
        let record = try await KeyboardCloudDictation().process(pcm, configuration: session.configuration,
          credentials: session.credentials, intent: session.intent, cursor: session.cursor,
          id: session.id, createdAt: session.startedAt, clipboard: session.clipboard.map { [$0] } ?? [],
          trace: trace, transcript: streamed)
        try Task.checkCancellation()
        self?.deliverDirect(record, session: session, pcm: pcm, trace: trace)
      } catch is CancellationError {} catch {
        guard let self, self.directSession?.id == session.id else { return }
        self.logDirect(session, pcm: pcm, trace: trace, polished: nil,
          failure: Self.directFailureReason(error))
        let message: String
        switch error as? KeyboardCloudFailure {
        case .emptyTranscript: message = "未识别到语音，请重试。"
        case .emptyResult: message = "文字模型返回空结果，请重试。"
        case .rejected(401), .rejected(403): message = "云端服务拒绝访问，请核对凭据。"
        default: message = "键盘语音处理失败，请检查网络和云端模型。"
        }
        self.failDirect(message, intent: session.intent)
      }
    }
  }

  private static func directFailureReason(_ error: Error) -> String {
    switch error as? KeyboardCloudFailure {
    case .configuration: "configuration"
    case .noAudio: "noAudio"
    case .emptyTranscript: "emptyTranscript"
    case .emptyResult: "emptyResult"
    case .rejected(let code): "rejected\(code)"
    case .network: "network"
    case nil: "error"
    }
  }

  /// Optimization-phase diagnostic record for a keyboard-direct dictation. The
  /// clipboard field only carries the redacted ⟪...⟫ text that was sent to the
  /// LLM (or the already-filtered attachedClipboard); file IO runs on the
  /// store's utility queue.
  private func logDirect(_ session: DirectSession, pcm: Data, trace: KeyboardCloudDictationTrace,
    polished: String?, failure: String?
  ) {
    let configuration = session.configuration
    let style = configuration.style(for: session.intent)
    let llm = style?.mode != "raw" || session.intent.kind == .translation ? configuration.llm : nil
    let signal = DiagnosticSignal.measure(pcm: pcm)
    let clipboard = trace.clipboardContext ?? session.clipboard
    let record = DiagnosticRecord.Dictation(
      id: session.id.uuidString, timestamp: DiagnosticLogStore.timestamp(), platform: "ios",
      source: "keyboardDirect",
      asrProvider: configuration.asr?.provider, asrModel: configuration.asr?.model,
      llmProvider: llm?.provider, llmModel: llm?.model,
      style: style?.id, durationMs: pcm.count / 32,
      avgRmsDb: signal?.avgRmsDb, peakRmsDb: signal?.peakRmsDb,
      context: DiagnosticRecord.Context(
        cursorBefore: session.cursor?.before, cursorAfter: session.cursor?.after,
        cursorSkippedReason: session.cursorSkippedReason,
        clipboard: clipboard, clipboardItemCount: clipboard == nil ? nil : 1,
        dictionaryCount: configuration.dictionary.count),
      asrRaw: trace.asrRaw, polished: polished, fallbackOrError: failure)
    diagnosticLog.append(.dictation(record))
  }

  private func deliverDirect(_ result: KeyboardDictationHistory, session: DirectSession,
    pcm: Data, trace: KeyboardCloudDictationTrace
  ) {
    guard directSession?.id == session.id else { return }
    guard keyboardIsVisible, view.window != nil, hasFullAccess, target == session.target, !isSensitiveInput,
      let mailbox else {
      logDirect(session, pcm: pcm, trace: trace, polished: result.finalText,
        failure: "fieldDisconnected")
      failDirect("输入框已断开，请重新选择输入框。", intent: session.intent)
      return
    }
    let replacedSelection = textDocumentProxy.selectedText?.isEmpty == false
    let before = textDocumentProxy.documentContextBeforeInput
    let after = textDocumentProxy.documentContextAfterInput
    resetDirect()
    var inserted = false
    edit { textDocumentProxy.insertText(result.finalText); inserted = true }
    guard inserted else {
      logDirect(session, pcm: pcm, trace: trace, polished: result.finalText,
        failure: "fieldDisconnected")
      failDirect("输入框已断开，请重新选择输入框。", intent: session.intent)
      return
    }
    var history = result
    if let target {
      undoRecord = KeyboardUndoRecord(target: target, text: history.finalText,
        before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
        replacedSelection: replacedSelection)
      if preferences.returnEditLearning && !replacedSelection && session.intent.kind == .dictation,
        textDocumentProxy.isSecureTextEntry == false,
        returnEditTracker.arm(document: target.documentID, receipt: history.id, inserted: history.finalText,
          beforeInsertion: before, afterInsertion: after, visibleBefore: textDocumentProxy.documentContextBeforeInput,
          visibleAfter: textDocumentProxy.documentContextAfterInput, uptime: ProcessInfo.processInfo.systemUptime) {
        history.editAnchorID = history.id
      }
      if let cursor = session.cursor, preferences.cursorContextEnabled && !replacedSelection {
        contextContinuity.acknowledge(document: target.documentID, scene: cursor.scene,
          before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
          uptime: ProcessInfo.processInfo.systemUptime)
      } else { contextContinuity.reset() }
    }
    localPhase = .done
    logDirect(session, pcm: pcm, trace: trace, polished: result.finalText, failure: nil)
    do {
      try mailbox.enqueueKeyboardHistory(history)
      SharedContainer.post(SharedContainer.keyboardHistoryNotification)
    } catch { notice = "文字已输入，键盘听写历史未能保存。" }
    refreshVoice()
  }

  private func resetDirect() {
    directCapture.cancel()
    directCapture.onStarted = nil; directCapture.onLevel = nil
    directCapture.onPCM = nil
    directCapture.onLimit = nil; directCapture.onFailure = nil
    directCapture.onInterrupted = nil
    streamingPump?.cancel()
    streamingPump = nil
    streamingASR = nil
    directTask?.cancel(); directTask = nil
    directSession = nil; directLevel = 0
    limitNotice = nil
    attachedClipboard = nil
    activeClient = nil; activeTarget = nil; activeTranslationTitle = nil
    automaticStart = false
    if let preferences = deferredPreferences {
      self.preferences = preferences
      deferredPreferences = nil
      updateOptionsMenu()
    }
    if keyboardIsVisible { prewarmDirectCaptureIfReady() }
  }

  private func failDirect(_ message: String, intent: KeyboardVoiceIntent) {
    if directSession != nil { resetDirect() }
    localPhase = .error
    directFallback = intent
    notice = message
    refreshVoice()
  }

  private func openDictationSetup() {
    if let url = URL(string: "vocaloom-ios://keyboard-installation") { openContainingApp(url) }
  }

  private func useCompatibilityVoice() {
    guard let intent = directFallback else { return }
    guard preferences.backgroundKeepAlive, let capabilities = configuredCapabilities, capabilities.allows(intent) else {
      openDictationSetup()
      return
    }
    directFallback = nil
    notice = nil
    beginVoice(intent: intent, capabilities: capabilities)
  }

  private func confirmHelpWriteInsertion() {
    guard confirmedPreviewID == nil, let preview = pendingGeneratedPreview,
      let start = activeStart, let client = activeClient, let target,
      target == activeTarget, snapshot.isFresh(), snapshot.hostEpoch == activeHostEpoch,
      snapshot.generatedPreview == preview, snapshot.sessionID == client,
      preview.isUsable(sessionID: client, target: target), start.intent.kind == .helpWrite,
      KeyboardVoiceDelivery.disposition(start: start, echoedIntent: snapshot.activeIntent,
        confirmedHelpWrite: true) == .insert else {
      notice = "帮写会话已失效，未插入文字。请取消后重新开始。"
      UIAccessibility.post(notification: .announcement, argument: notice)
      return
    }
    if send(.confirmGeneratedPreview, session: client, target: target, previewID: preview.id) {
      confirmedPreviewID = preview.id
      refreshVoice()
    }
  }

  private func voiceFeedback(starting: Bool) {
    if preferences.haptics && hasFullAccess {
      let generator = starting ? voiceStartFeedback : voiceStopFeedback
      generator.impactOccurred(intensity: 1.0)
    }
    // Recording start/stop: haptic only, so no click is picked up by the mic.
  }

  private func voiceFailureFeedback() {
    guard preferences.haptics && hasFullAccess else { return }
    voiceErrorFeedback.notificationOccurred(.error)
  }

  private func edit(_ operation: () -> Void) {
    guard DocumentIdentity.read(from: textDocumentProxy) != nil else {
      stopForDestinationChange()
      return
    }
    undoRecord = nil
    selfEditing = true
    operation()
    selfEditing = false
    revision &+= 1
  }

  private func beginDelete() {
    endDelete()
    guard let documentID = DocumentIdentity.read(from: textDocumentProxy) else { return }
    deleteDocumentID = documentID
    delete()
    let delay = Timer(timeInterval: DeleteTiming.delay, repeats: false) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self, self.repeatDelete() else { return }
        let repeating = Timer(timeInterval: DeleteTiming.interval, repeats: true) { [weak self] timer in
          let keepDeleting = MainActor.assumeIsolated { self?.repeatDelete() ?? false }
          if !keepDeleting { timer.invalidate() }
        }
        self.deleteTimer = repeating
        RunLoop.main.add(repeating, forMode: .common)
      }
    }
    deleteTimer = delay
    RunLoop.main.add(delay, forMode: .common)
  }

  private func repeatDelete() -> Bool {
    guard let deleteDocumentID, deleteDocumentID == DocumentIdentity.read(from: textDocumentProxy),
      keyboardIsVisible else { endDelete(); return false }
    delete()
    return self.deleteDocumentID != nil
  }

  private func endDelete() {
    deleteTimer?.invalidate()
    deleteTimer = nil
    deleteDocumentID = nil
  }

  private func voiceAction(_ action: VoiceGesture.Action) {
    switch action {
    case .start:
      startVoice(kind: .dictation)
    case .stop, .cancel:
      if directSession != nil {
        if action == .stop { finishDirect() }
        else {
          resetDirect()
          contextContinuity.reset()
          localPhase = .cancelled
          refreshVoice()
        }
        return
      }
      if action == .cancel {
        cursorCapture = nil
        contextContinuity.reset()
        voiceProgress.reset()
        hideLearnedCapsule()
        learningSession = nil
        returnedEdit = nil
      }
      // Host resolution may complete after the user cancels preparation.
      // Retire its request ID before any callback can open the containing app.
      if foregroundHandoffID != nil {
        foregroundHandoffID = nil
        handoffInputAnchor = nil
        localPhase = .cancelled
        refreshVoice()
        return
      }
      if action == .cancel {
        if let hostID = activeHostActivationID { ignoredHostActivationID = hostID }
        else if let live = liveHostActivation { ignoredHostActivationID = live.id }
      }
      if action == .cancel, var returned = returnedHostActivation {
        returned.phase = .cancelled
        try? mailbox?.updateHostVoice(returned)
        returnedHostActivation = nil
        refreshVoice(); return
      }
      if action == .cancel { pendingGeneratedPreview = nil; confirmedPreviewID = nil }
      if pendingStart != nil {
        clearStartHandshake()
        pendingStart = nil; activeClient = nil; activeHostActivationID = nil; activeTarget = nil; activeStart = nil
        activeHostEpoch = nil
        localPhase = .cancelled
        refreshVoice(); return
      }
      guard let client = activeClient, let target = activeTarget else {
        activeClient = nil; activeHostActivationID = nil; activeStart = nil; activeHostEpoch = nil
        localPhase = .cancelled
        refreshVoice(); return
      }
      let kind: CommandKind = action == .cancel ? .cancel : .stop
      if action == .stop && localPhase == .recording { voiceFeedback(starting: false) }
      guard send(kind, session: client, target: target) else {
        // Best-effort cancellation; the host's missing lease is also terminal.
        if kind != .cancel { _ = send(.cancel, session: client, target: target) }
        activeClient = nil; activeTarget = nil; activeStart = nil; activeHostEpoch = nil
        heartbeat?.invalidate(); localPhase = .error
        notice = "暂时无法连接语音，请重试。"; refreshVoice(); return
      }
      if action == .stop { voiceProgress.stopped(session: client) }
      localPhase = action == .cancel ? .cancelled : .processing
      if action == .cancel {
        activeClient = nil; activeHostActivationID = nil; activeTarget = nil; activeStart = nil
        heartbeat?.invalidate()
      }
      refreshVoice()
    }
  }

  private func beginVoice(intent: KeyboardVoiceIntent, capabilities: KeyboardVoiceCapabilities?,
    automatic: Bool = false) {
    guard hasFullAccess, mailbox != nil, activeClient == nil, !isSensitiveInput else { return }
    automaticStart = automatic
    voiceProgress.reset()
    voiceFeedback(starting: true)
    clearStartHandshake()
    activeHostActivationID = nil
    activeHostEpoch = nil
    activeStart = KeyboardVoiceStart(intent: intent, capabilities: capabilities, language: preferences.language)
    activeTranslationTitle = capabilities?.translationTargets.first { $0.id == intent.targetLanguage }?.title
    pendingGeneratedPreview = nil; confirmedPreviewID = nil
    // Freeze the destination before yielding to UIKit: a tap must never migrate
    // to a field selected before the asynchronous handshake callback runs.
    let requestedTarget = target
    hideLearnedCapsule()
    learningSession = nil
    returnedEdit = nil
    if preferences.returnEditLearning, let requestedTarget, intent.kind == .dictation,
      textDocumentProxy.isSecureTextEntry == false {
      returnedEdit = returnEditTracker.settle(document: requestedTarget.documentID,
        before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
        sensitive: isSensitiveInput, hasSelection: textDocumentProxy.selectedText?.isEmpty == false,
        uptime: ProcessInfo.processInfo.systemUptime)
    } else {
      returnEditTracker.reset()
    }
    compatibilityClipboard = canUseClipboard && intent.kind != .helpWrite ? attachedClipboard : nil
    attachedClipboard = nil
    cursorCapture = nil
    if intent.kind != .helpWrite, preferences.cursorContextEnabled,
      textDocumentProxy.isSecureTextEntry == false, !isSensitiveInput, let requestedTarget {
      cursorCapture = contextContinuity.capture(document: requestedTarget.documentID,
        before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
        uptime: ProcessInfo.processInfo.systemUptime)
    } else {
      contextContinuity.reset()
    }
    let client = UUID()
    NSLog("OPENLESS_START_REQUEST id=%@ kind=%@ target=%@ fresh=%d backgroundReady=%d",
      client.uuidString, intent.kind.rawValue, requestedTarget?.documentID.uuidString ?? "nil",
      snapshot.isFresh(), snapshot.backgroundReady)
    let requestedAt = ProcessInfo.processInfo.systemUptime
    pendingStart = client
    activeClient = client
    localPhase = .starting
    refreshVoice()
    DispatchQueue.main.async { [weak self] in
      guard let self, self.pendingStart == client else { return }
      guard let current = self.target, current == requestedTarget, self.keyboardIsVisible else {
        self.pendingStart = nil; self.activeClient = nil; self.activeHostActivationID = nil; self.activeTarget = nil
        self.activeStart = nil
        self.cursorCapture = nil
        self.returnedEdit = nil
        self.localPhase = .inactive; self.notice = "输入框已断开，请重新选择输入框。"; self.refreshVoice()
        return
      }
      self.activeTarget = current
      self.startHandshake = KeyboardStartHandshake(id: client, target: current, uptime: requestedAt)
      self.advancePendingStart()
    }
  }

  private func startIdleHeartbeat() {
    idleHeartbeat?.invalidate()
    idleHeartbeat = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] timer in
      let finished = MainActor.assumeIsolated {
        guard let self else { return true }
        guard self.viewIfLoaded?.window != nil, self.activeClient == nil else { return false }
        self.refreshConnectionIfNeeded()
        // Renew only a live host lease. Explicit entry/tap handshakes may reconnect a stale host.
        if self.snapshot.isFresh(), self.hasFullAccess, self.mailbox != nil, let target = self.target {
          self.send(.ping, session: nil, target: target)
        }
        self.scheduleReturnedVoiceInsertion()
        self.refreshVoice()
        return false
      }
      if finished { timer.invalidate() }
    }
  }

  private func ping() {
    guard directSession == nil else { return }
    if pendingStart != nil {
      advancePendingStart()
      return
    }
    guard mailbox != nil, let target else { return }
    if let activeClient, let activeTarget {
      // Reattachment probes must preserve ownership of a recording/result that
      // this controller still holds. A nil-session ping explicitly means the
      // keyboard no longer owns the old session, even if its document matches.
      send(.ping, session: activeClient, target: activeTarget)
      return
    }
    send(.ping, session: nil, target: target)
  }

  private func clearStartHandshake() {
    startHandshake = nil
    requestTimeout?.invalidate()
    requestTimeout = nil
  }

  private func finishPendingStart(_ message: String) {
    voiceFailureFeedback()
    clearStartHandshake()
    pendingStart = nil; activeClient = nil; activeHostActivationID = nil
    activeTarget = nil; activeStart = nil; activeHostEpoch = nil
    localPhase = .inactive
    cursorCapture = nil
    returnedEdit = nil
    notice = message
    refreshVoice()
  }

  private func scheduleStartRetry(after delay: TimeInterval, probe: Bool = false) {
    guard let handshake = startHandshake else { return }
    let id = handshake.id, destination = handshake.target
    requestTimeout?.invalidate()
    requestTimeout = Timer.scheduledTimer(withTimeInterval: max(0.01, delay), repeats: false) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self, self.pendingStart == id, self.startHandshake?.id == id else { return }
        guard self.keyboardIsVisible, self.target == destination else {
          self.stopForDestinationChange(); return
        }
        if probe { self.send(.ping, session: nil, target: destination) }
        self.advancePendingStart()
      }
    }
  }

  private func advancePendingStart() {
    guard var handshake = startHandshake, pendingStart == handshake.id,
      let intent = activeStart?.intent else { return }
    let action = handshake.advance(snapshot: snapshot, intent: intent, currentTarget: target,
      date: Date(), uptime: ProcessInfo.processInfo.systemUptime)
    startHandshake = handshake
    switch action {
    case .probe:
      NSLog("OPENLESS_START_PROBE id=%@ age=%.3f", handshake.id.uuidString, Date().timeIntervalSince(snapshot.updatedAt))
      send(.ping, session: nil, target: handshake.target)
      scheduleStartRetry(after: KeyboardStartHandshake.probeTimeout)
    case .awaitResponse(let delay):
      scheduleStartRetry(after: delay)
    case .waitForHost:
      notice = snapshot.phase.isBusy ? "正在等待上一段语音完成…" : "正在准备…"
      scheduleStartRetry(after: 0.5, probe: true)
    case .start:
      guard let capabilities = snapshot.capabilities else { return }
      clearStartHandshake()
      notice = nil
      activeStart = KeyboardVoiceStart(intent: intent, capabilities: capabilities, language: preferences.language)
      sendStart(handshake.id)
    case .openHost:
      if automaticStart {
        finishPendingStart("录音保活已断开，请点击开始录音。")
        return
      }
      NSLog("OPENLESS_START_HANDOFF reason=%@ fresh=%d phase=%@ backgroundReady=%d foreground=%d",
        snapshot.isFresh() ? "no-background-session" : "host-probe-timeout",
        snapshot.isFresh(), snapshot.phase.rawValue, snapshot.backgroundReady, snapshot.inForeground)
      fallbackToForegroundVoice()
    case .expired:
      finishPendingStart("语音仍在处理中，请稍后再试。")
    case .unavailable:
      finishPendingStart("语音配置已变更，请重新选择。")
    case .targetChanged:
      finishPendingStart("输入框已断开，请重新选择输入框。")
    case .hostChanged:
      finishPendingStart("主应用会话已更新，请重新开始。")
    case .finished: break
    }
    refreshVoice()
  }

  private func sendStart(_ client: UUID) {
    guard pendingStart == client else { return }
    guard let activeTarget, target == activeTarget, keyboardIsVisible, view.window != nil, !isSensitiveInput else {
      finishPendingStart("输入框已断开，请重新选择输入框。")
      return
    }
    guard let start = activeStart, let revision = start.capabilityRevision,
      capabilities?.revision == revision, capabilities?.allows(start.intent) == true else {
      voiceFailureFeedback()
      pendingStart = nil; activeClient = nil; activeHostActivationID = nil; self.activeTarget = nil; activeStart = nil
      localPhase = .inactive; notice = "语音配置已变更，请重新选择。"; refreshVoice(); return
    }
    guard snapshot.isFresh(), snapshot.canStart, snapshot.inForeground || snapshot.backgroundReady,
      !automaticStart || snapshot.backgroundReady else {
      voiceFailureFeedback()
      pendingStart = nil; activeClient = nil; activeHostActivationID = nil; self.activeTarget = nil; activeStart = nil
      localPhase = .inactive; notice = "当前无法开始录音，请手动打开 VocaLoom。"; refreshVoice(); return
    }
    activeHostEpoch = snapshot.hostEpoch
    guard send(.start, session: client, target: activeTarget) else {
      voiceFailureFeedback()
      pendingStart = nil; activeClient = nil; activeHostActivationID = nil; self.activeTarget = nil
      activeStart = nil; activeHostEpoch = nil; pendingGeneratedPreview = nil; confirmedPreviewID = nil
      heartbeat?.invalidate(); requestTimeout?.invalidate()
      localPhase = .inactive; notice = "无法发送录音请求，请重试。"; refreshVoice(); return
    }
    pendingStart = nil
    startAcknowledgementDeadline = Date().addingTimeInterval(5)
    startSessionHeartbeat(client, target: activeTarget)
  }

  private func startSessionHeartbeat(_ client: UUID, target activeTarget: InputTarget) {
    heartbeat?.invalidate()
    heartbeat = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] timer in
      let finished = MainActor.assumeIsolated {
        guard let self, self.activeClient == client,
          self.view.window != nil || self.disappearGrace != nil else { return true }
        if self.voiceProgress.expired(session: client) {
          self.voiceAction(.cancel)
          self.notice = "处理等待超时，请重试；已有结果可在 VocaLoom 中查看。"
          self.refreshVoice()
          return true
        }
        if let deadline = self.startAcknowledgementDeadline, Date() >= deadline {
          self.voiceFailureFeedback()
          self.startAcknowledgementDeadline = nil
          self.voiceAction(.cancel)
          self.notice = "主应用未确认本次录音，请重试。"
          self.refreshVoice()
          return true
        }
        let previewExpired = self.pendingGeneratedPreview.map {
          !$0.isUsable(sessionID: client, target: activeTarget)
        } ?? false
        guard self.snapshot.isFresh(), !previewExpired else {
          if self.activeHostActivationID == client {
            // This timer is not a user cancel. Detach only; the App owns capture.
            self.stopForDestinationChange()
            self.notice = "键盘连接已断开，请打开 VocaLoom 查看录音。"
          } else {
            self.voiceAction(.cancel)
            self.notice = "语音连接已中断，请在 VocaLoom 中检查。"
          }
          self.refreshVoice()
          return true
        }
        self.send(.ping, session: client, target: activeTarget)
        return false
      }
      if finished { timer.invalidate() }
    }
  }

  @discardableResult
  private func send(_ kind: CommandKind, session: UUID?, target: InputTarget, previewID: UUID? = nil) -> Bool {
    var command = VoiceCommand(
      kind: kind, sessionID: session, hostEpoch: kind == .ping ? nil : activeHostEpoch ?? snapshot.hostEpoch,
      target: target, language: activeStart?.language ?? preferences.language)
    command.previewID = previewID
    if kind == .start, automaticStart { command.automaticStart = true }
    if kind == .start, let session, let endpoint = snapshot.contextEndpoint, !isSensitiveInput {
      let cursor = preferences.cursorContextEnabled ? cursorCapture : nil
      let edit = preferences.returnEditLearning ? returnedEdit : nil
      if cursor != nil || edit != nil || compatibilityClipboard != nil {
        let token = UUID()
        var packet = VolatileKeyboardContext.Packet(token: token, session: session,
          epoch: snapshot.hostEpoch, target: target, expires: Date().addingTimeInterval(5), cursor: cursor)
        packet.clipboard = compatibilityClipboard
        if let edit {
          if learningReceiver == nil {
            learningReceiver = VolatileKeyboardContext.Receiver<VolatileKeyboardContext.LearningReply>()
            learningReceiver?.onMessage = { [weak self] in self?.receiveLearningReplies() }
          }
          if let replyEndpoint = learningReceiver?.endpoint {
            packet.returnEdit = edit
            packet.replyEndpoint = replyEndpoint
            learningSession = session
          }
        }
        if VolatileKeyboardContext.send(packet, to: endpoint) { command.contextToken = token }
        else { cursorCapture = nil; learningSession = nil }
      }
      returnedEdit = nil
    }
    if kind == .start || kind == .confirmGeneratedPreview {
      guard let start = activeStart, start.attachMetadata(to: &command) else {
        notice = "语音配置尚未就绪，请在主应用刷新后重试。"
        return false
      }
    }
    do {
      guard let mailbox else { throw ContractError.unavailable }
      try mailbox.enqueue(command)
      SharedContainer.post(SharedContainer.commandsNotification)
      return true
    } catch { notice = "暂时无法连接语音，请重试。"; refreshVoice(); return false }
  }

  private func refreshVocabularyProposals() {
    proposalButton.isHidden = true
    guard hasFullAccess, !localPhase.isBusy, let mailbox,
      let proposals = try? mailbox.value(VocabularyProposals.self, for: VocabularyProposals.mailboxKey),
      let words = try? mailbox.value(VocabularySnapshot.self, for: VocabularySnapshot.mailboxKey),
      (try? proposals.validate()) != nil, (try? words.validate()) != nil,
      proposals.generation == words.generation, !proposals.visible().isEmpty else { return }
    proposalButton.accessibilityLabel = uiText.text("纠正建议")
    let menus: [UIMenuElement] = proposals.visible().map { proposal in
      UIMenu(title: proposal.phrase, children: [
        UIAction(title: uiText.text("添加到词典")) { [weak self] _ in
          self?.sendVocabularyDecision(.init(action: .accept, proposalID: proposal.id, expectedGeneration: proposals.generation))
        },
        UIAction(title: uiText.text("忽略")) { [weak self] _ in
          self?.sendVocabularyDecision(.init(action: .reject, proposalID: proposal.id, expectedGeneration: proposals.generation))
        }
      ])
    }
    let dismiss = UIAction(title: uiText.text("关闭")) { [weak self] _ in
      self?.sendVocabularyDecision(.init(action: .dismiss, proposalID: nil, expectedGeneration: proposals.generation))
    }
    proposalButton.menu = UIMenu(title: uiText.text("纠正建议"), children: menus + [dismiss])
    proposalButton.isHidden = false
  }

  private func sendVocabularyDecision(_ decision: VocabularyDecision) {
    guard hasFullAccess, !localPhase.isBusy, snapshot.isFresh(), let target, let mailbox else { return }
    var command = VoiceCommand(kind: .vocabularyDecision, sessionID: UUID(), hostEpoch: snapshot.hostEpoch,
      target: target, language: preferences.language)
    command.vocabularyDecision = decision
    do { try mailbox.enqueue(command); SharedContainer.post(SharedContainer.commandsNotification); proposalButton.isHidden = true }
    catch { notice = "无法保存纠正建议，请重试。"; refreshVoice() }
  }

  private func recordReaderStatus(configuration: KeyboardDictationReaderStatus.Configuration,
    revision: UUID?, detail: String?, credentialLocation: KeyboardCredentialLocation? = nil,
    credentialError: String? = nil
  ) {
    let status = KeyboardDictationReaderStatus(configuration: configuration, revision: revision,
      detail: detail, credentialLocation: credentialLocation, credentialError: credentialError)
    readerStatus = status
    guard status.signature != readerStatusSignature else { return }
    readerStatusSignature = status.signature
    try? mailbox?.set(status, for: KeyboardDictationReaderStatus.mailboxKey)
  }

  private func readState() {
    readReturnedHostVoice()
    readInterfacePreferences()
    refreshVocabularyProposals()
    // A corrupt configuration must not block the snapshot and preferences read.
    var configurationState = KeyboardDictationReaderStatus.Configuration.absent
    var configurationError: String?
    var config: KeyboardDictationConfiguration?
    do {
      config = try mailbox?.value(Optional<KeyboardDictationConfiguration>.self,
        for: KeyboardDictationConfiguration.mailboxKey) ?? nil
      configurationState = config == nil ? .absent : .present
    } catch {
      configurationState = .decodeFailed
      configurationError = String(describing: error)
    }
    directPublishStatus = try? mailbox?.value(
      KeyboardDictationPublishStatus.self, for: KeyboardDictationPublishStatus.mailboxKey)
    // Keep the credential outcome from the last load so routine reads do not
    // flip the signature (and rewrite the mailbox) after every successful tap.
    let carryCredentials = readerStatus?.configuration == configurationState
      && readerStatus?.revision == config?.revision
    recordReaderStatus(configuration: configurationState, revision: config?.revision,
      detail: configurationError,
      credentialLocation: carryCredentials ? readerStatus?.credentialLocation : nil,
      credentialError: carryCredentials ? readerStatus?.credentialError : nil)
    do {
      let granted = try mailbox?.value(Bool.self, for: KeyboardDictationConfiguration.microphonePermissionKey) ?? false
      if directConfiguration != config {
        directConfiguration = config
        updateOptionsMenu()
      }
      directMicrophoneGranted = granted
      if let saved = try mailbox?.value(
        KeyboardPreferences.self, for: SharedContract.preferencesKey), saved.version == 1,
        saved != preferences
      {
        if !saved.cursorContextEnabled {
          if let session = directSession, session.cursor != nil {
            resetDirect(); localPhase = .cancelled
          }
          cursorCapture = nil
          contextContinuity.reset()
        }
        if !saved.returnEditLearning {
          returnedEdit = nil
          returnEditTracker.reset()
          learningReceiver = nil
          learningSession = nil
          hideLearnedCapsule()
        }
        if automaticStart && activeClient != nil && !saved.automaticRecording {
          stopForDestinationChange()
        }
        if localPhase.isBusy {
          deferredPreferences = saved
        } else {
          preferences = saved
          view.setNeedsLayout()
          updateOptionsMenu()
        }
      }
      if let session = directSession, config?.revision != session.configuration.revision || !granted {
        failDirect("语音配置已变更，请重新选择。", intent: session.intent)
      }
      guard let next = try mailbox?.value(VoiceSnapshot.self, for: SharedContract.snapshotKey) else {
        refreshVoice(); return
      }
      // Public configuration can offer a foreground handoff after the host lease
      // expires. Live phase, insertion and canStart remain behind the freshness gate.
      if cachedConfiguredCapabilities != next.configuredVoiceCapabilities {
        cachedConfiguredCapabilities = next.configuredVoiceCapabilities
        updateOptionsMenu()
      }
      guard next.isFresh() else { refreshVoice(); return }
      let hostChanged = activeClient != nil && activeHostEpoch != nil && activeHostEpoch != next.hostEpoch
      snapshot = next
      if directSession != nil || directFallback != nil { refreshVoice(); return }
      if activeClient == nil, let live = liveHostActivation, live.id != ignoredHostActivationID,
        next.sessionID == live.id, next.phase.isBusy, let target {
        activeClient = live.id; activeHostActivationID = live.id
        activeTarget = target; activeHostEpoch = next.hostEpoch
        activeStart = KeyboardVoiceStart(intent: live.intent, capabilities: nil, language: live.language)
        activeTranslationTitle = live.intent.targetLanguage
        localPhase = next.phase; startAcknowledgementDeadline = nil
        startSessionHeartbeat(live.id, target: target)
      }
      if next.sessionID == activeClient, activeClient != nil { startAcknowledgementDeadline = nil }
      if hostChanged {
        stopForDestinationChange()
        notice = "主应用会话已更新，录音已中断，请重新开始。"
        refreshVoice(); return
      }
      if let client = pendingStart {
        advancePendingStart()
        if pendingStart == client || activeClient != client { refreshVoice(); return }
      }
      if (activeClient != nil && next.sessionID == activeClient)
        || (activeClient == nil && !next.phase.isBusy && ![.error, .cancelled].contains(next.phase))
      {
        localPhase = voiceProgress.phase(next.phase, session: activeClient)
        notice = next.phase == .error ? "本次语音未完成，请重试。" : nil
        if next.phase == .error || next.phase == .cancelled { pendingGeneratedPreview = nil; confirmedPreviewID = nil }
        if let preview = next.generatedPreview, let start = activeStart,
          start.intent.kind == .helpWrite, ![VoicePhase.error, .cancelled].contains(next.phase) {
          let valid = activeClient == preview.sessionID && activeTarget == preview.target
            && target == preview.target && next.activeIntent == start.intent
            && preview.isUsable(sessionID: preview.sessionID, target: preview.target)
          if !valid || (pendingGeneratedPreview != nil && pendingGeneratedPreview != preview) {
            notice = "帮写预览已失效，未插入文字。"
            voiceAction(.cancel)
          } else {
            pendingGeneratedPreview = preview
            localPhase = .awaitingInsertion
          }
        }
        if let insertion = next.insertion, insertion.target.keyboardID == keyboardID,
          insertion.sessionID == activeClient, insertion.target == activeTarget,
          ![VoicePhase.cancelled, .error].contains(next.phase), let start = activeStart {
          let confirmed = pendingGeneratedPreview.map {
            confirmedPreviewID == $0.id && $0.matches(insertion)
          } ?? false
          switch KeyboardVoiceDelivery.disposition(start: start, echoedIntent: next.activeIntent,
            confirmedHelpWrite: confirmed) {
          case .reject:
            notice = "主应用返回的会话意图不匹配，未插入文字。"
            voiceAction(.cancel)
          case .preview:
            notice = "帮写尚未确认，未插入文字。"
            voiceAction(.cancel)
          case .insert:
            if try insert(insertion) {
              pendingGeneratedPreview = nil; confirmedPreviewID = nil
            }
          }
        }
        if [.done, .cancelled, .error].contains(next.phase), pendingGeneratedPreview == nil {
          activeStart = nil
          cursorCapture = nil
          automaticStart = false
          activeHostEpoch = nil
          activeClient = nil; activeHostActivationID = nil
          activeTarget = nil
          heartbeat?.invalidate()
          if let prefs = deferredPreferences {
            deferredPreferences = nil
            preferences = prefs
            view.setNeedsLayout()
            updateOptionsMenu()
          }
        }
      }
      refreshVoice()
    } catch { notice = "暂时无法连接语音，请重试。"; refreshVoice() }
  }

  private func insert(_ request: InsertionRequest) throws -> Bool {
    guard let mailbox else { return false }
    guard let target, !isSensitiveInput else { receipt(request, state: .targetChanged); return false }
    guard let claimed = try mailbox.claimInsertion(request.id, target: target) else {
      if let state = try mailbox.insertion(request.id)?.state,
        [.targetChanged, .uncertain].contains(state)
      {
        receipt(request, state: state)
      }
      return false
    }
    // A delayed UIKit text/selection notification for OUR write must not
    // cancel a successfully delivered Core session.
    let mayTrackDictation = activeStart?.intent.kind == .dictation
    activeClient = nil; activeHostActivationID = nil
    activeTarget = nil
    activeStart = nil
    pendingStart = nil
    clearStartHandshake()
    heartbeat?.invalidate()
    let replacedSelection = textDocumentProxy.selectedText?.isEmpty == false
    let trackEdit = preferences.returnEditLearning && !replacedSelection
      && textDocumentProxy.isSecureTextEntry == false && mayTrackDictation
    let beforeInsertion = trackEdit ? textDocumentProxy.documentContextBeforeInput : nil
    let afterInsertion = trackEdit ? textDocumentProxy.documentContextAfterInput : nil
    var didInsert = false
    edit {
      textDocumentProxy.insertText(claimed.text)
      didInsert = true
    }
    guard didInsert else {
      // edit can refuse a detached document after the durable claim succeeded.
      // Revoke conservatively; do not acknowledge a write that never happened.
      try? mailbox.revokeInsertion(claimed.id)
      localPhase = .error
      notice = "输入框已断开，文字未写入；请在主应用复制结果。"
      receipt(claimed, state: .uncertain)
      return false
    }
    if let updatedTarget = self.target {
      undoRecord = KeyboardUndoRecord(target: updatedTarget, text: claimed.text,
        before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
        replacedSelection: replacedSelection)
    }
    automaticStart = false
    voiceProgress.reset()
    // UIKit has already accepted the write. Settle local UI even if durable
    // acknowledgement fails; never retry insertText for this delivery ID.
    pendingGeneratedPreview = nil; confirmedPreviewID = nil; activeHostEpoch = nil
    localPhase = .done
    do {
      try mailbox.acknowledgeInsertion(claimed.id)
      if trackEdit {
        returnEditTracker.arm(document: claimed.target.documentID, receipt: claimed.id, inserted: claimed.text,
          beforeInsertion: beforeInsertion, afterInsertion: afterInsertion,
          visibleBefore: textDocumentProxy.documentContextBeforeInput, visibleAfter: textDocumentProxy.documentContextAfterInput,
          uptime: ProcessInfo.processInfo.systemUptime)
      } else {
        returnEditTracker.reset()
      }
      if let context = cursorCapture, preferences.cursorContextEnabled, !replacedSelection {
        contextContinuity.acknowledge(document: claimed.target.documentID, scene: context.scene,
          before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
          uptime: ProcessInfo.processInfo.systemUptime)
      } else {
        contextContinuity.reset()
      }
      receipt(claimed, state: .submitted)
    } catch {
      try? mailbox.revokeInsertion(claimed.id)
      localPhase = .error
      notice = "文字可能已写入，但回执未保存；请核对输入框，不会自动重试。"
      receipt(claimed, state: .uncertain)
      contextContinuity.reset()
    }
    cursorCapture = nil
    return true
  }

  private func receipt(_ request: InsertionRequest, state: InsertionState) {
    var command = VoiceCommand(
      kind: .insertionReceipt, sessionID: request.sessionID, hostEpoch: snapshot.hostEpoch,
      target: request.target, language: preferences.language)
    command.insertionID = request.id
    command.receipt = state
    try? mailbox?.enqueue(command)
    SharedContainer.post(SharedContainer.commandsNotification)
  }

  private func undoLastInsertion() {
    guard !localPhase.isBusy, let record = undoRecord,
      record.matches(target: target, before: textDocumentProxy.documentContextBeforeInput,
        after: textDocumentProxy.documentContextAfterInput, selection: textDocumentProxy.selectedText) else {
      undoRecord = nil; refreshVoice(); return
    }
    undoRecord = nil
    var expected = record.before
    // Stop if a host transforms context; never delete unrelated text.
    for _ in record.text {
      guard DocumentIdentity.read(from: textDocumentProxy) == record.target.documentID,
        textDocumentProxy.documentContextBeforeInput == expected,
        textDocumentProxy.documentContextAfterInput == record.after,
        textDocumentProxy.selectedText?.isEmpty != false else { break }
      edit { textDocumentProxy.deleteBackward() }
      expected.removeLast()
    }
    refreshVoice()
  }

  private func receiveLearningReplies() {
    guard preferences.returnEditLearning, keyboardIsVisible, !isSensitiveInput,
      let target, let learningSession else { return }
    for reply in learningReceiver?.takeMessages() ?? [] where
      reply.session == learningSession && reply.epoch == snapshot.hostEpoch && reply.expires > Date()
      && reply.target.keyboardID == target.keyboardID && reply.target.documentID == target.documentID {
      pendingLearningReply = reply
    }
    if !localPhase.isBusy { showPendingLearnedWords() }
  }

  private func showPendingLearnedWords() {
    guard let reply = pendingLearningReply else { return }
    hideLearnedCapsule()
    guard reply.expires > Date(), reply.session == learningSession else { return }
    for word in reply.words.prefix(2) where !word.id.isEmpty && word.id.utf8.count <= 128 {
      var config = UIButton.Configuration.filled()
      config.cornerStyle = .capsule
      config.baseBackgroundColor = .secondarySystemFill
      config.baseForegroundColor = .label
      config.buttonSize = .small
      config.contentInsets = NSDirectionalEdgeInsets(top: 3, leading: 8, bottom: 3, trailing: 8)
      config.title = String(word.phrase.prefix(24))
      config.image = UIImage(systemName: word.added == true ? "arrow.uturn.backward" : "plus")
      config.imagePadding = 4
      let button = UIButton(configuration: config)
      button.heightAnchor.constraint(greaterThanOrEqualToConstant: CGFloat(KeyboardSizing.minimumTarget)).isActive = true
      button.titleLabel?.lineBreakMode = .byTruncatingTail
      button.accessibilityLabel = uiText.text(word.added == true ? "撤销已添加词条" : "添加到词典") + " " + word.phrase
      button.addAction(UIAction { [weak self] _ in self?.actOnLearnedWord(word, session: reply.session) }, for: .touchUpInside)
      learnedCapsule.addArrangedSubview(button)
    }
    guard !learnedCapsule.arrangedSubviews.isEmpty else { return }
    learnedCapsule.isHidden = false
    refreshClipboardAccessory()
    view.setNeedsLayout()
    capsuleExpiry = Task { [weak self] in
      do { try await Task.sleep(for: .milliseconds(4_500)) } catch { return }
      self?.hideLearnedCapsule()
    }
  }

  private func actOnLearnedWord(_ word: KeyboardLearnedWord, session: UUID) {
    guard keyboardIsVisible, !localPhase.isBusy, preferences.returnEditLearning, hasFullAccess,
      !isSensitiveInput, let target, let mailbox, session == learningSession else { return }
    var command = VoiceCommand(kind: .learnedWord, sessionID: session, hostEpoch: snapshot.hostEpoch,
      target: target, language: preferences.language)
    command.learnedWordAction = .init(id: word.id, operation: word.added == true ? .undo : .accept)
    do {
      try mailbox.enqueue(command)
      SharedContainer.post(SharedContainer.commandsNotification)
      learningFeedback.selectionChanged()
      hideLearnedCapsule()
    } catch {
      notice = "词条操作未完成。"
      refreshVoice()
    }
  }

  private func hideLearnedCapsule() {
    capsuleExpiry?.cancel()
    capsuleExpiry = nil
    pendingLearningReply = nil
    for button in learnedCapsule.arrangedSubviews {
      learnedCapsule.removeArrangedSubview(button)
      button.removeFromSuperview()
    }
    learnedCapsule.isHidden = true
    refreshClipboardAccessory()
    viewIfLoaded?.setNeedsLayout()
  }

  private func updateStyleMenu() {
    let capabilities = configuredCapabilities
    guard styleButton.menu == nil || capabilities != styleMenuCapabilities
      || selectedStyleID != styleMenuSelection || directConfiguration?.activeStyleID != styleMenuAppSelection
      || interfacePreferences.language != styleMenuLanguage else { return }
    styleMenuCapabilities = capabilities
    styleMenuSelection = selectedStyleID
    styleMenuAppSelection = directConfiguration?.activeStyleID
    styleMenuLanguage = interfacePreferences.language
    let styles = capabilities?.styleCatalog ?? capabilities?.styles ?? []
    let effectiveStyle = selectedStyleID ?? directConfiguration?.activeStyleID ?? "builtin.raw"
    let title = styles.first { $0.id == effectiveStyle }?.title ?? (effectiveStyle == "builtin.raw" ? "原文" : "模式不可用")
    styleButton.configuration?.title = showsToolTitles ? uiText.text(title) : nil
    styleButton.accessibilityLabel = uiText.text("选择风格")
    styleButton.accessibilityValue = uiText.text(title)
    styleButton.titleLabel?.lineBreakMode = .byTruncatingTail
    var actions = [
      UIAction(title: uiText.text("跟随主 App 风格"), state: selectedStyleID == nil ? .on : .off) { [weak self] _ in
        self?.applyVoiceStyle(nil)
      },
      UIAction(title: uiText.text("原文"), state: selectedStyleID == "builtin.raw" ? .on : .off) { [weak self] _ in
        self?.applyVoiceStyle("builtin.raw")
      }
    ]
    actions += styles.filter { $0.id != "builtin.raw" }.map { style in
      let ready = configuredCapabilities?.styles.contains(where: { $0.id == style.id }) == true
      let action = UIAction(title: style.title, state: style.id == selectedStyleID ? .on : .off) { [weak self] _ in
        guard let self else { return }
        self.applyVoiceStyle(style.id)
      }
      if !ready { action.subtitle = uiText.text("需设置文字模型") }
      return action
    }
    let manage = UIAction(title: uiText.text("管理风格与模型"), image: UIImage(systemName: "slider.horizontal.3")) { [weak self] _ in
      guard let url = URL(string: "vocaloom-ios://styles") else { return }
      self?.openContainingApp(url)
    }
    styleButton.menu = UIMenu(title: uiText.text("听写与翻译风格（不用于帮写）"), children: [
      UIMenu(options: .displayInline, children: actions),
      UIMenu(options: .displayInline, children: [manage])])
  }

  private func applyVoiceStyle(_ id: String?) {
    selectedStyleID = id
    directFallback = nil
    notice = selectedStyleRequiresSetup ? "此风格需要文字模型，请在 VocaLoom 中配置。" : nil
    refreshVoice()
  }

  private func explainVoiceAvailability() {
    refreshConnectionIfNeeded(force: true)
    if !hasFullAccess {
      notice = "设置 → VocaLoom 键盘 → 允许完全访问\n仅语音需要此权限"
    } else if mailbox == nil {
      if let url = URL(string: "vocaloom-ios://home") { openContainingApp(url) }
      notice = "请核对重签描述文件的 App Group 权限。"
    } else if isSensitiveInput {
      notice = "敏感输入框已停用语音。"
    } else if target == nil {
      notice = "请先选择输入框。"
    } else {
      startVoice(kind: .dictation)
    }
    refreshVoice()
    UIAccessibility.post(notification: .announcement, argument: status.text)
  }

  private func stopForDestinationChange() {
    if directSession != nil { resetDirect() }
    attachedClipboard = nil
    compatibilityClipboard = nil
    closeClipboard()
    directFallback = nil
    voiceProgress.reset()
    cursorCapture = nil
    returnedEdit = nil
    hideLearnedCapsule()
    learningSession = nil
    NSLog("OPENLESS_DESTINATION detach client=%@ pending=%d hostActivation=%d backgroundReady=%d",
      activeClient?.uuidString ?? "nil", pendingStart != nil, activeHostActivationID != nil, snapshot.backgroundReady)
    foregroundHandoffID = nil
    clearStartHandshake()
    // Foreground/system recordings deliver through a later explicit preview.
    // UIKit reattachment and selection callbacks must not stop that independent
    // recording. Direct keyboard sessions still freeze their original target.
    if let client = activeClient, activeHostActivationID != client, let activeTarget, pendingStart == nil {
      send(.cancel, session: client, target: activeTarget)
    }
    pendingStart = nil
    automaticStart = false
    activeClient = nil; activeHostActivationID = nil
    self.activeTarget = nil
    activeStart = nil
    activeHostEpoch = nil
    pendingGeneratedPreview = nil; confirmedPreviewID = nil
    localPhase = localPhase.isBusy ? .cancelled : .inactive
    heartbeat?.invalidate()
    requestTimeout?.invalidate()
  }

  private func fallbackToForegroundVoice() {
    guard pendingStart != nil, let intent = activeStart?.intent else { return }
    clearStartHandshake()
    pendingStart = nil; activeClient = nil; activeHostActivationID = nil
    activeTarget = nil; activeStart = nil; activeHostEpoch = nil
    localPhase = .inactive
    cursorCapture = nil
    returnedEdit = nil
    requestForegroundVoice(intent)
  }

  private func requestForegroundVoice(_ intent: KeyboardVoiceIntent) {
    guard hasFullAccess, let mailbox, activeClient == nil, foregroundHandoffID == nil else { return }
    guard let target else { notice = "请先选择输入框。"; refreshVoice(); return }
    handoffInputAnchor = HandoffInputAnchor(target: target,
      before: textDocumentProxy.documentContextBeforeInput, after: textDocumentProxy.documentContextAfterInput,
      selection: textDocumentProxy.selectedText)
    let query = UUID()
    let deadline = ProcessInfo.processInfo.systemUptime + 20
    foregroundHandoffID = query
    localPhase = .starting
    notice = "正在准备录音，随后返回原应用。"
    refreshVoice()
    OLKeyboardResolveHostBundleIdentifier(self) { [weak self] source in
      Task { @MainActor in
        guard let self, self.foregroundHandoffID == query else { return }
        self.foregroundHandoffID = nil
        self.localPhase = .inactive
        guard self.keyboardIsVisible, self.hasFullAccess, self.view.window != nil, self.target == target,
          ProcessInfo.processInfo.systemUptime < deadline else {
          self.refreshVoice(); return
        }
        let request = HostVoiceActivation(target: target, language: self.preferences.language,
          intent: intent, startOnOpen: true, sourceApplication: source)
        NSLog("OPENLESS_VOICE_HANDOFF request=%@ source=%@ target=%@", request.id.uuidString,
          source ?? "nil", target.documentID.uuidString)
        self.ignoredHostActivationID = nil
        do {
          try mailbox.requestHostVoice(request, replacingUnresponsiveHost: true)
          SharedContainer.post(SharedContainer.commandsNotification)
          self.openContainingApp(request.activationURL)
        } catch { self.notice = "无法创建录音请求，请稍后重试。" }
        self.refreshVoice()
      }
    }
  }

  private func readReturnedHostVoice() {
    guard hasFullAccess, let mailbox,
      let value = try? mailbox.value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey),
      value.isValid(), value.id != ignoredHostActivationID else {
      liveHostActivation = nil; returnedHostActivation = nil; return
    }
    liveHostActivation = [.starting, .recording, .processing].contains(value.phase) ? value : nil
    guard value.phase == .ready, value.text?.isEmpty == false else {
      returnedHostActivation = nil; return
    }
    returnedHostActivation = value
    scheduleReturnedVoiceInsertion()
  }

  private func scheduleReturnedVoiceInsertion() {
    guard keyboardIsVisible, !returnedInsertionScheduled, !deliveringReturnedInsertion,
      returnedHostActivation != nil else { return }
    returnedInsertionScheduled = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.returnedInsertionScheduled = false
      self.insertReturnedVoiceIntoCurrentInput()
    }
  }

  private func insertReturnedVoiceIntoCurrentInput() {
    guard keyboardIsVisible, view.window != nil, !deliveringReturnedInsertion, directSession == nil,
      let returned = returnedHostActivation, let mailbox, returned.isValid(), target != nil, !isSensitiveInput else { return }
    deliveringReturnedInsertion = true
    defer { deliveringReturnedInsertion = false }
    // The user's recording is meant for the field available after the return.
    // Rebind here; a new keyboard UUID/revision is normal across an app switch.
    // The durable claim and insertText remain synchronous and at-most-once.
    guard let destination = target else { return }
    do {
      let request = try mailbox.prepareHostVoiceInsertion(returned.id, target: destination)
      let didInsert = try insert(request)
      returnedHostActivation = nil
      ignoredHostActivationID = returned.id
      if !didInsert {
        localPhase = .error
        notice = "本次未再次写入；请核对输入框，结果保留在主应用供复制。"
      } else {
        notice = nil
      }
    } catch {
      notice = "暂时无法连接语音，请重试。"
    }
    refreshVoice()
  }

  private func openContainingApp(_ url: URL) {
    let dispatched = urlBridge.open(url) { [weak self] accepted in
      NSLog("OPENLESS_HOST_URL accepted=%d destination=%@", accepted, url.host ?? "")
      if !accepted {
        self?.notice = "请打开 VocaLoom 继续录音。"
        self?.refreshVoice()
      }
    }
    if !dispatched {
      notice = "请打开 VocaLoom 继续录音。"
      refreshVoice()
    }
  }

  private func openApp() {
    guard let url = URL(string: "vocaloom-ios://settings") else { return }
    openContainingApp(url)
  }
}

private final class VoiceDeleteButton: UIButton {
  var onAccessibilityDelete: (() -> Void)?

  override func accessibilityActivate() -> Bool {
    guard isEnabled, let onAccessibilityDelete else { return false }
    onAccessibilityDelete()
    return true
  }
}
