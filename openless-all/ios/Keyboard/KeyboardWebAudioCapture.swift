import OpenLessShared
import UIKit
import WebKit

/// Owns one recording. The page contains only bundled code and cannot navigate
/// or make network requests. Only the Swift processing stage contacts providers.
final class KeyboardWebAudioCapture: NSObject, WKUIDelegate, WKNavigationDelegate, WKScriptMessageHandler {
  enum Failure: Error { case permission, unavailable }

  static let pcmStallSeconds = 8
  static let startupStallSeconds = 12
  static let interruptionGraceSeconds: TimeInterval = 2

  private static let bridge = "keyboardAudio"
  private static let origin = URL(string: "https://keyboard-dictation.invalid/")!
  private var limit = KeyboardDictationConfiguration.recordingLimit
    * KeyboardDictationConfiguration.pcmBytesPerSecond
  private var webView: WKWebView?
  private var pcm = Data()
  private var pcmCount = 0
  private var pcmFile: URL?
  private var pcmHandle: FileHandle?
  private var lifecycle: Task<Void, Never>?
  private var hiddenGrace: Task<Void, Never>?
  private var activity = ContinuousClock.now
  private var started = false
  private var pageReady = false
  private var captureRequested = false
  private var prepared = false
  var onStarted: (() -> Void)?
  var onLevel: ((Float) -> Void)?
  var onPCM: ((Data) -> Void)?
  var onLimit: (() -> Void)?
  var onFailure: ((Failure) -> Void)?
  var onInterrupted: (() -> Void)?

  /// Loads the hidden page without calling `getUserMedia`, so the mic indicator
  /// stays off until the user actually starts dictation.
  func prepare(in container: UIView) {
    guard webView == nil else { return }
    attachPage(in: container)
    prepared = true
    captureRequested = false
  }

  func start(in container: UIView, limitSeconds: Int = KeyboardDictationConfiguration.recordingLimit) {
    limit = max(1, limitSeconds) * KeyboardDictationConfiguration.pcmBytesPerSecond
    if webView == nil { attachPage(in: container) }
    pcm = Data()
    started = false
    activity = .now
    openPCMFile()
    captureRequested = true
    beginCaptureIfReady()
    startWatchdog()
  }

  func finish() -> Data {
    stopCapture(keepPage: prepared)
    let recording = collectedPCM()
    resetPCM()
    return recording
  }

  func cancel() {
    stopCapture(keepPage: false)
    resetPCM()
  }

  func teardown() {
    prepared = false
    cancel()
  }

  private func attachPage(in container: UIView) {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    configuration.allowsInlineMediaPlayback = true
    configuration.mediaTypesRequiringUserActionForPlayback = []
    configuration.userContentController.add(WeakHandler(self), name: Self.bridge)
    let page = WKWebView(frame: CGRect(x: 0, y: 0, width: 1, height: 1), configuration: configuration)
    page.alpha = 0.01
    page.isUserInteractionEnabled = false
    page.accessibilityElementsHidden = true
    page.uiDelegate = self
    page.navigationDelegate = self
    pageReady = false
    webView = page
    container.addSubview(page)
    page.loadHTMLString(Self.document, baseURL: Self.origin)
  }

  private func startWatchdog() {
    lifecycle?.cancel()
    lifecycle = Task { [weak self] in
      while !Task.isCancelled {
        do { try await Task.sleep(for: .seconds(1)) } catch { return }
        guard let self, let page = self.webView else { return }
        let stall = self.started ? Self.pcmStallSeconds : Self.startupStallSeconds
        let windowMissing = page.window == nil && self.hiddenGrace == nil
        guard !windowMissing,
          self.activity.duration(to: .now) < .seconds(stall) else {
          self.fail(.unavailable)
          return
        }
        page.evaluateJavaScript("window.captureHeartbeat?.()", completionHandler: nil)
      }
    }
  }

  private func beginCaptureIfReady() {
    guard captureRequested, pageReady, let page = webView else { return }
    page.evaluateJavaScript("void window.captureStart?.()") { [weak self, weak page] _, error in
      if let self, self.webView === page, error != nil { self.fail(.unavailable) }
    }
  }

  private func stopCapture(keepPage: Bool) {
    lifecycle?.cancel()
    lifecycle = nil
    hiddenGrace?.cancel()
    hiddenGrace = nil
    captureRequested = false
    started = false
    guard let page = webView else { return }
    page.evaluateJavaScript("window.captureStop?.()")
    page.setMicrophoneCaptureState(.none, completionHandler: nil)
    if keepPage { return }
    webView = nil
    pageReady = false
    page.configuration.userContentController.removeScriptMessageHandler(forName: Self.bridge)
    page.uiDelegate = nil
    page.navigationDelegate = nil
    page.removeFromSuperview()
  }

  private func fail(_ error: Failure) {
    cancel()
    onFailure?(error)
  }

  private func openPCMFile() {
    resetPCM()
    let url = FileManager.default.temporaryDirectory
      .appendingPathComponent("vocaloom-keyboard-\(UUID().uuidString).pcm")
    FileManager.default.createFile(atPath: url.path, contents: nil)
    pcmFile = url
    pcmHandle = try? FileHandle(forWritingTo: url)
  }

  private func collectedPCM() -> Data {
    try? pcmHandle?.close()
    pcmHandle = nil
    if let pcmFile, let data = try? Data(contentsOf: pcmFile), !data.isEmpty { return data }
    return pcm
  }

  private func resetPCM() {
    try? pcmHandle?.close()
    pcmHandle = nil
    if let pcmFile { try? FileManager.default.removeItem(at: pcmFile) }
    pcmFile = nil
    pcm = Data()
    pcmCount = 0
  }

  private func noteHidden() {
    hiddenGrace?.cancel()
    hiddenGrace = Task { [weak self] in
      do { try await Task.sleep(for: .seconds(Self.interruptionGraceSeconds)) } catch { return }
      guard let self, self.captureRequested else { return }
      if self.started, self.pcmCount >= 640 {
        self.onInterrupted?()
      } else {
        self.fail(.unavailable)
      }
    }
  }

  func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
    initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
    decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void
  ) {
    let authorized = self.webView === webView && webView.window != nil && frame.isMainFrame
      && origin.host == Self.origin.host && origin.protocol == "https" && type == .microphone
      && captureRequested
    decisionHandler(authorized ? .grant : .deny)
  }

  func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
  ) {
    let url = navigationAction.request.url
    decisionHandler(self.webView === webView && (url == Self.origin || url?.absoluteString == "about:blank")
      ? .allow : .cancel)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    guard self.webView === webView else { return }
    pageReady = true
    beginCaptureIfReady()
  }

  func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: any Error
  ) {
    if self.webView === webView { fail(.unavailable) }
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    if self.webView === webView { fail(.unavailable) }
  }

  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
    guard let page = webView, message.webView === page, message.frameInfo.isMainFrame,
      message.name == Self.bridge, let body = message.body as? [String: Any],
      let event = body["event"] as? String else { return }
    switch event {
    case "permission": fail(.permission)
    case "unavailable": fail(.unavailable)
    case "hidden":
      if captureRequested { noteHidden() }
    case "visible":
      hiddenGrace?.cancel()
      hiddenGrace = nil
      activity = .now
    case "pcm":
      guard captureRequested, let encoded = body["data"] as? String, encoded.utf8.count <= 856,
        let bytes = Data(base64Encoded: encoded), bytes.count == 640,
        let rms = body["rms"] as? Double, rms.isFinite else { return }
      activity = .now
      if pcmHandle != nil {
        try? pcmHandle?.write(contentsOf: bytes)
      } else {
        pcm.append(bytes)
      }
      pcmCount += bytes.count
      onPCM?(bytes)
      if !started {
        started = true
        onStarted?()
      }
      onLevel?(Float(min(max(rms, 0), 1)))
      if pcmCount >= limit { onLimit?() }
    default: break
    }
  }

  private final class WeakHandler: NSObject, WKScriptMessageHandler {
    weak var owner: KeyboardWebAudioCapture?
    init(_ owner: KeyboardWebAudioCapture) { self.owner = owner }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
      owner?.userContentController(controller, didReceive: message)
    }
  }

  // Both Web Audio paths run the same resampler and deliver one 20 ms block.
  private static let document = #"""
    <!doctype html><html><head>
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' blob:; worker-src blob:">
    </head><body><script>
    'use strict';
    const send = event => window.webkit.messageHandlers.keyboardAudio.postMessage(event);
    let active = false, stream, context, source, processor, watchdog;
    let lastHeartbeat = 0;

    class PCMEncoder {
      constructor(rate, emit) {
        this.step = rate / 16000;
        this.used = 0;
        this.sum = 0;
        this.power = 0;
        this.block = new Int16Array(320);
        this.count = 0;
        this.emit = emit;
      }

      write(samples) {
        for (const sample of samples) {
          let remaining = 1;
          while (remaining > 1e-8) {
            const weight = Math.min(remaining, this.step - this.used);
            this.sum += sample * weight;
            this.used += weight;
            remaining -= weight;
            if (this.used >= this.step - 1e-8) {
              const value = Math.max(-1, Math.min(1, this.sum / this.step));
              this.block[this.count++] = Math.round(value * (value < 0 ? 32768 : 32767));
              this.power += value * value;
              this.used = 0;
              this.sum = 0;
              if (this.count === this.block.length) {
                const data = this.block.buffer;
                const rms = Math.sqrt(this.power / this.count);
                this.block = new Int16Array(320);
                this.count = 0;
                this.power = 0;
                this.emit({ data, rms });
              }
            }
          }
        }
      }
    }

    function publish({data, rms}) {
      if (!active) return;
      const bytes = new Uint8Array(data);
      let text = '';
      for (const byte of bytes) text += String.fromCharCode(byte);
      send({ event: 'pcm', data: btoa(text), rms });
    }

    function stop() {
      active = false;
      clearInterval(watchdog);
      stream?.getTracks().forEach(track => track.stop());
      processor?.disconnect();
      source?.disconnect();
      if (context && context.state !== 'closed') context.close().catch(() => {});
      stream = processor = source = context = undefined;
    }

    function fail(event) {
      if (!active) return;
      stop();
      send({ event });
    }

    window.captureStop = stop;
    window.captureHeartbeat = () => { lastHeartbeat = Date.now(); };
    window.captureStart = async () => {
      if (active) return;
      active = true;
      lastHeartbeat = Date.now();
      watchdog = setInterval(() => { if (Date.now() - lastHeartbeat > 8000) stop(); }, 500);
      try {
        if (!navigator.mediaDevices?.getUserMedia) { fail('unavailable'); return; }
        if (navigator.audioSession) {
          navigator.audioSession.type = 'play-and-record';
          navigator.audioSession.addEventListener('statechange', () => {
            if (navigator.audioSession.state === 'interrupted') fail('unavailable');
          });
        }
        const media = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 }, video: false });
        if (!active) { media.getTracks().forEach(track => track.stop()); return; }
        stream = media;
        stream.getAudioTracks().forEach(track => track.addEventListener('ended', () => fail('unavailable')));
        const audio = new AudioContext();
        context = audio;
        source = audio.createMediaStreamSource(stream);
        if (audio.audioWorklet) {
          const code = PCMEncoder.toString() + `
            ;registerProcessor("keyboard-pcm", class extends AudioWorkletProcessor {
              constructor() {
                super();
                this.encoder = new PCMEncoder(sampleRate, frame => this.port.postMessage(frame, [frame.data]));
              }
              process(inputs) {
                const samples = inputs[0]?.[0];
                if (samples) this.encoder.write(samples);
                return true;
              }
            });`;
          const moduleURL = URL.createObjectURL(new Blob([code], {type: 'text/javascript'}));
          try {
            await audio.audioWorklet.addModule(moduleURL);
            if (!active) return;
            processor = new AudioWorkletNode(audio, 'keyboard-pcm');
            processor.port.onmessage = event => publish(event.data);
            processor.onprocessorerror = () => fail('unavailable');
          } catch {
            // ScriptProcessor is the compatibility path when the worklet can't load.
          } finally {
            URL.revokeObjectURL(moduleURL);
          }
        }
        if (!active) return;
        if (!processor) {
          processor = audio.createScriptProcessor(1024, 1, 1);
          const encoder = new PCMEncoder(audio.sampleRate, publish);
          processor.onaudioprocess = event => encoder.write(event.inputBuffer.getChannelData(0));
        }
        const mute = audio.createGain();
        mute.gain.value = 0;
        source.connect(processor).connect(mute).connect(audio.destination);
        await audio.resume();
      } catch (error) {
        fail(error?.name === 'NotAllowedError' ? 'permission' : 'unavailable');
      }
    };
    window.addEventListener('pagehide', () => send({ event: 'hidden' }));
    window.addEventListener('pageshow', () => send({ event: 'visible' }));
    document.addEventListener('visibilitychange', () => {
      send({ event: document.hidden ? 'hidden' : 'visible' });
    });
    </script></body></html>
    """#
}
