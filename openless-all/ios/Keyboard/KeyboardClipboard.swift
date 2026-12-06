import ImageIO
import OpenLessShared
import UIKit
import UniformTypeIdentifiers

final class KeyboardPasteControl: UIView {
  private static let textTypes = [UTType.text.identifier, UTType.url.identifier]
  private static let imageTypes = [UTType.jpeg, .heic, .png, .gif, .webP, .heif].map(\.identifier)
  var onPaste: (([NSItemProvider]) -> Void)?

  init(images: Bool) {
    super.init(frame: .zero)
    pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: Self.textTypes + (images ? Self.imageTypes : []))
    var configuration = UIPasteControl.Configuration()
    configuration.displayMode = .iconOnly
    let control = UIPasteControl(configuration: configuration)
    control.accessibilityIdentifier = images ? "keyboardPasteHistory" : "keyboardPasteContext"
    control.target = self
    control.translatesAutoresizingMaskIntoConstraints = false
    addSubview(control)
    NSLayoutConstraint.activate([
      control.leadingAnchor.constraint(equalTo: leadingAnchor),
      control.trailingAnchor.constraint(equalTo: trailingAnchor),
      control.topAnchor.constraint(equalTo: topAnchor),
      control.bottomAnchor.constraint(equalTo: bottomAnchor),
      widthAnchor.constraint(greaterThanOrEqualToConstant: 44)
    ])
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

  override func paste(itemProviders: [NSItemProvider]) { onPaste?(itemProviders) }

  static func read(_ providers: [NSItemProvider], imageStore: Mailbox?,
    completion: @escaping @MainActor @Sendable (String?, Bool) -> Void) {
    for provider in providers {
      let isMovie = provider.hasItemConformingToTypeIdentifier(UTType.movie.identifier)
      if let imageStore, !isMovie,
        let type = imageTypes.first(where: provider.hasItemConformingToTypeIdentifier) {
        provider.loadFileRepresentation(forTypeIdentifier: type) { url, _ in
          // The provider's temporary file is only valid inside this callback.
          let saved = url.flatMap { try? imageStore.recordClipboardImage(from: $0, type: type) } ?? false
          Task { @MainActor in completion(nil, saved) }
        }
        return
      }
      if provider.canLoadObject(ofClass: NSString.self) {
        _ = provider.loadObject(ofClass: NSString.self) { item, _ in
          let text = item as? String
          Task { @MainActor in completion(text, false) }
        }
        return
      }
      if provider.canLoadObject(ofClass: NSURL.self) {
        _ = provider.loadObject(ofClass: NSURL.self) { item, _ in
          let url = item as? URL
          let text = url.flatMap { $0.isFileURL ? nil : $0.absoluteString }
          Task { @MainActor in completion(text, false) }
        }
        return
      }
    }
    completion(nil, false)
  }
}

final class KeyboardClipboardPanel: UIView, UITableViewDataSource, UITableViewDelegate {
  private let table = UITableView(frame: .zero, style: .plain)
  private let header = UIStackView()
  private let importButton = KeyboardPasteControl(images: true)
  private let done = UIButton(type: .system)
  private let select = UIButton(type: .system)
  private let clear = UIButton(type: .system)
  private var thumbnails: [(id: UUID, image: UIImage, bytes: Int)] = []
  private var thumbnailBytes = 0
  private static let maximumThumbnailBytes = 720_000
  private var entries: [ClipboardHistoryEntry] = []
  private var selected = Set<UUID>()
  private var selecting = false
  private var allowsContext = false
  private var text = InterfaceLocalizer(language: .system)
  private var store: Mailbox?
  var onClose: (() -> Void)?
  var onInsert: ((ClipboardHistoryEntry) -> Void)?
  var onContext: (([UUID]) -> Void)?
  var onImport: (([NSItemProvider]) -> Void)?
  var onChange: (() -> Void)?

  override init(frame: CGRect) {
    super.init(frame: frame)
    backgroundColor = .secondarySystemBackground
    layer.cornerRadius = 12
    clipsToBounds = true
    accessibilityIdentifier = "keyboardClipboardPanel"
    header.spacing = 5
    header.alignment = .fill
    header.addArrangedSubview(importButton)
    header.addArrangedSubview(select)
    header.addArrangedSubview(UIView())
    header.addArrangedSubview(clear)
    header.addArrangedSubview(done)
    for button in [select, clear, done] {
      button.widthAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    }
    header.heightAnchor.constraint(equalToConstant: 44).isActive = true
    select.addAction(UIAction { [weak self] _ in self?.selectTapped() }, for: .touchUpInside)
    clear.showsMenuAsPrimaryAction = true
    done.setImage(UIImage(systemName: "xmark"), for: .normal)
    done.addAction(UIAction { [weak self] _ in self?.onClose?() }, for: .touchUpInside)
    importButton.onPaste = { [weak self] in self?.onImport?($0) }
    table.dataSource = self
    table.delegate = self
    table.backgroundColor = .clear
    table.rowHeight = 48
    table.accessibilityIdentifier = "keyboardClipboardList"
    let body = UIStackView(arrangedSubviews: [header, table])
    body.axis = .vertical
    body.translatesAutoresizingMaskIntoConstraints = false
    addSubview(body)
    NSLayoutConstraint.activate([
      body.topAnchor.constraint(equalTo: topAnchor),
      body.bottomAnchor.constraint(equalTo: bottomAnchor),
      body.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
      body.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -4)
    ])
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

  func open(_ store: Mailbox, text: InterfaceLocalizer, allowsContext: Bool) {
    self.store = store
    self.text = text
    self.allowsContext = allowsContext
    selecting = false
    selected.removeAll()
    isHidden = false
    done.accessibilityLabel = text.text("关闭")
    clear.accessibilityLabel = text.text("清空剪贴板历史")
    clear.setImage(UIImage(systemName: "trash"), for: .normal)
    clear.menu = UIMenu(children: [UIAction(title: text.text("清空剪贴板历史"),
      image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
        self?.delete(nil)
      }])
    reload()
  }

  func close() {
    isHidden = true
    store = nil
    entries.removeAll()
    selected.removeAll()
    clearThumbnails()
    table.reloadData()
  }

  func reload() {
    entries = (try? store?.clipboardHistory()) ?? []
    selected.formIntersection(entries.map(\.id))
    clear.isEnabled = !entries.isEmpty
    updateSelectionButton()
    table.reloadData()
  }

  private func delete(_ id: UUID?) {
    guard let store else { return }
    do {
      try store.deleteClipboardEntry(id)
      clearThumbnails()
      reload()
      onChange?()
    } catch { return }
  }

  private func selectTapped() {
    if selecting, !selected.isEmpty {
      onContext?(entries.filter { selected.contains($0.id) }.map(\.id))
      return
    }
    selecting.toggle()
    updateSelectionButton()
    table.reloadData()
  }

  private func updateSelectionButton() {
    select.isHidden = !allowsContext
    let title = selecting ? (selected.isEmpty ? "取消选择" : "使用所选文本") : "选择上下文"
    select.setTitle(text.text(title), for: .normal)
    select.titleLabel?.font = .preferredFont(forTextStyle: .caption1)
  }

  func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { entries.count }

  func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
    let reuseID = "clipboard"
    let cell = tableView.dequeueReusableCell(withIdentifier: reuseID)
      ?? UITableViewCell(style: .subtitle, reuseIdentifier: reuseID)
    let entry = entries[indexPath.row]
    cell.textLabel?.text = entry.isImage ? text.text("图片") : entry.preview
    cell.textLabel?.numberOfLines = 1
    cell.detailTextLabel?.text = Date(timeIntervalSince1970: Double(entry.copiedAtMs) / 1_000)
      .formatted(date: .abbreviated, time: .shortened)
    cell.imageView?.image = entry.isImage ? thumbnail(entry.id) ?? UIImage(systemName: "photo") : nil
    cell.accessoryType = selected.contains(entry.id) ? .checkmark : .none
    cell.selectionStyle = selecting && entry.isImage ? .none : .default
    return cell
  }

  func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
    tableView.deselectRow(at: indexPath, animated: true)
    let entry = entries[indexPath.row]
    guard selecting else { onInsert?(entry); return }
    guard !entry.isImage else { return }
    if !selected.insert(entry.id).inserted { selected.remove(entry.id) }
    updateSelectionButton()
    tableView.reloadRows(at: [indexPath], with: .none)
  }

  func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath)
    -> UISwipeActionsConfiguration? {
    let id = entries[indexPath.row].id
    let delete = UIContextualAction(style: .destructive, title: text.text("删除")) { [weak self] _, _, done in
      self?.delete(id)
      done(true)
    }
    return UISwipeActionsConfiguration(actions: [delete])
  }

  private func thumbnail(_ id: UUID) -> UIImage? {
    if let cached = thumbnails.first(where: { $0.id == id }) { return cached.image }
    guard let url = store?.clipboardImageURL(id: id),
      let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
      let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: 80
      ] as CFDictionary)
    else { return nil }
    let bytes = image.bytesPerRow * image.height
    guard bytes <= Self.maximumThumbnailBytes else { return nil }
    while thumbnailBytes + bytes > Self.maximumThumbnailBytes {
      thumbnailBytes -= thumbnails.removeFirst().bytes
    }
    let thumbnail = UIImage(cgImage: image, scale: 2, orientation: .up)
    thumbnails.append((id: id, image: thumbnail, bytes: bytes))
    thumbnailBytes += bytes
    return thumbnail
  }

  private func clearThumbnails() {
    thumbnails.removeAll()
    thumbnailBytes = 0
  }
}
