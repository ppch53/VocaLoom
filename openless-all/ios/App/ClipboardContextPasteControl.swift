import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// UIKit asks for paste permission in response to this visible user action.
struct ClipboardContextPasteControl: UIViewRepresentable {
  var onPaste: ([String]) -> Void

  func makeUIView(context: Context) -> PasteTarget { PasteTarget(onPaste: onPaste) }
  func updateUIView(_ view: PasteTarget, context: Context) { view.onPaste = onPaste }

  final class PasteTarget: UIView {
    var onPaste: ([String]) -> Void
    private var request: UUID?

    init(onPaste: @escaping ([String]) -> Void) {
      self.onPaste = onPaste
      super.init(frame: .zero)
      pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.plainText.identifier])
      let control = UIPasteControl(configuration: .init())
      control.target = self
      control.translatesAutoresizingMaskIntoConstraints = false
      control.accessibilityIdentifier = "pasteDictationContext"
      addSubview(control)
      NSLayoutConstraint.activate([
        control.leadingAnchor.constraint(equalTo: leadingAnchor),
        control.trailingAnchor.constraint(equalTo: trailingAnchor),
        control.topAnchor.constraint(equalTo: topAnchor),
        control.bottomAnchor.constraint(equalTo: bottomAnchor)
      ])
    }

    required init?(coder: NSCoder) { nil }

    override func canPaste(_ itemProviders: [NSItemProvider]) -> Bool {
      itemProviders.count == 1 && itemProviders.first?.canLoadObject(ofClass: NSString.self) == true
    }

    override func paste(itemProviders: [NSItemProvider]) {
      guard canPaste(itemProviders), let provider = itemProviders.first else { onPaste([]); return }
      let id = UUID()
      request = id
      _ = provider.loadObject(ofClass: NSString.self) { [weak self] result, _ in
        let text = result.map { $0 as String }
        Task { @MainActor [weak self] in
          guard let self, self.request == id, self.window != nil else { return }
          self.request = nil
          self.onPaste(text.map { [$0] } ?? [])
        }
      }
    }

    override func didMoveToWindow() {
      super.didMoveToWindow()
      if window == nil { request = nil }
    }
  }
}
