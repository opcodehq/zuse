#if os(iOS)
  import SwiftUI
  import UIKit

  /// A reply's prose as text the system draws, rather than a view for every paragraph and list
  /// item: far quicker to lay out, and it can be selected.
  @MainActor enum ReplyText {
    private static let size: CGFloat = 16
    private final class Box {
      let text: NSAttributedString?
      init(_ text: NSAttributedString?) { self.text = text }
    }
    private static let cache: NSCache<NSString, Box> = {
      let cache = NSCache<NSString, Box>()
      cache.countLimit = 400
      return cache
    }()

    /// `nil` when there is more than prose in it: code, tables, quotes, pictures or maths.
    static func prose(_ markdown: String) -> NSAttributedString? {
      let key = markdown as NSString
      if let hit = cache.object(forKey: key) { return hit.text }
      let text = build(markdown)
      cache.setObject(Box(text), forKey: key)
      return text
    }

    private struct Place: Equatable {
      var heading = 0
      var depth = 0
    }

    private static func build(_ markdown: String) -> NSAttributedString? {
      guard markdown.reduce(0, { $0 + ($1 == "$" ? 1 : 0) }) < 2,
        let parsed = try? AttributedString(markdown: markdown)
      else { return nil }
      let result = NSMutableAttributedString()
      var block: Int?
      var place = Place()
      var items = Set<Int>()
      var paragraph = NSParagraphStyle.default
      for run in parsed.runs {
        guard run.imageURL == nil, let parts = run.presentationIntent?.components,
          let leaf = parts.first
        else { return nil }
        if leaf.identity != block {
          let previous = block == nil ? nil : place
          block = leaf.identity
          place = Place()
          var item: (id: Int, ordinal: Int)?
          var ordered: Bool?
          for part in parts {
            switch part.kind {
            case .paragraph: break
            case .header(let level): place.heading = level
            case .orderedList: ordered = ordered ?? true
            case .unorderedList: ordered = ordered ?? false
            case .listItem(let ordinal):
              place.depth += 1
              if item == nil { item = (part.identity, ordinal) }
            default: return nil
            }
          }
          let marked = item.map { items.insert($0.id).inserted } ?? false
          paragraph = style(place, after: previous, marked: marked)
          if previous != nil { result.append(NSAttributedString(string: "\n")) }
          if marked, let item {
            let number = ordered == true
            result.append(
              NSAttributedString(
                string: "\t\(number ? "\(item.ordinal)." : "•")\t",
                attributes: [
                  .font: font(scale: 1, weight: .regular),
                  .foregroundColor: number ? UIColor.label : .secondaryLabel,
                  .paragraphStyle: paragraph,
                ]))
          }
        }
        let intent = run.inlinePresentationIntent ?? []
        var string = String(parsed[run.range].characters)
        if intent.contains(.lineBreak) {
          string = "\u{2028}"
        } else if intent.contains(.softBreak) {
          string = " "
        }
        result.append(
          NSAttributedString(
            string: string, attributes: attributes(intent, place, run.link, paragraph)))
      }
      return result
    }

    private static func style(_ place: Place, after previous: Place?, marked: Bool)
      -> NSParagraphStyle
    {
      let style = NSMutableParagraphStyle()
      style.lineSpacing = lineSpacing
      if let previous {
        style.paragraphSpacingBefore =
          if place.heading > 0 {
            size * 0.9
          } else if previous.heading > 0 {
            2
          } else if marked, previous.depth > 0 {
            0
          } else {
            size * 0.32
          }
      }
      if place.depth > 0 {
        let indent = CGFloat(place.depth) * 26
        style.headIndent = indent
        style.firstLineHeadIndent = marked ? 0 : indent
        style.tabStops = [
          NSTextTab(textAlignment: .right, location: indent - 7),
          NSTextTab(textAlignment: .left, location: indent),
        ]
      }
      return style
    }
    nonisolated fileprivate static let lineSpacing: CGFloat = 3.84

    private static func attributes(
      _ intent: InlinePresentationIntent, _ place: Place, _ link: URL?,
      _ paragraph: NSParagraphStyle
    ) -> [NSAttributedString.Key: Any] {
      let scales: [CGFloat] = [1, 1.25, 1.15, 1.06, 1, 1, 0.94]
      let scale = scales[min(place.heading, 6)]
      let strong = intent.contains(.stronglyEmphasized)
      var values: [NSAttributedString.Key: Any] = [
        .foregroundColor: UIColor.label, .paragraphStyle: paragraph,
        .font: font(
          scale: scale, weight: strong ? .semibold : place.heading > 0 ? .medium : .regular,
          italic: intent.contains(.emphasized), code: intent.contains(.code)),
      ]
      if intent.contains(.code) { values[.backgroundColor] = codeBackground }
      if intent.contains(.strikethrough) {
        values[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
      }
      if let link { values[.link] = link }
      return values
    }
    private static let codeBackground = UIColor { traits in
      traits.userInterfaceStyle == .dark
        ? UIColor(white: 1, alpha: 0.08) : UIColor(white: 0, alpha: 0.045)
    }

    private struct FontKey: Hashable {
      let size: CGFloat
      let weight: UIFont.Weight
      let italic: Bool
      let code: Bool
    }
    private static var fonts: [FontKey: UIFont] = [:]
    private static func font(
      scale: CGFloat, weight: UIFont.Weight, italic: Bool = false, code: Bool = false
    ) -> UIFont {
      let key = FontKey(size: size * scale, weight: weight, italic: italic, code: code)
      if let font = fonts[key] { return font }
      var font =
        code
        ? UIFont.monospacedSystemFont(ofSize: key.size * 0.88, weight: weight)
        : UIFont.systemFont(ofSize: key.size, weight: weight)
      if italic,
        let slanted = font.fontDescriptor.withSymbolicTraits(
          font.fontDescriptor.symbolicTraits.union(.traitItalic))
      {
        font = UIFont(descriptor: slanted, size: font.pointSize)
      }
      fonts[key] = font
      return font
    }
  }

  struct ReplyTextView: UIViewRepresentable {
    let text: NSAttributedString

    func makeUIView(context: Context) -> ReplyUITextView {
      let view = ReplyUITextView()
      view.delegate = context.coordinator
      return view
    }
    func updateUIView(_ view: ReplyUITextView, context: Context) {
      context.coordinator.openURL = context.environment.openURL
      view.show(text)
    }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ReplyUITextView, context: Context)
      -> CGSize?
    {
      guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
      return CGSize(width: width, height: uiView.height(for: width))
    }
    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator: NSObject, UITextViewDelegate {
      var openURL: OpenURLAction?
      func textView(
        _ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction
      ) -> UIAction? {
        guard case .link(let url) = textItem.content, let openURL else { return defaultAction }
        return UIAction { _ in openURL(url) }
      }
    }
  }

  /// Draws the tint behind inline code as tall as its letters, not its line.
  private final class ReplyLayoutManager: NSLayoutManager {
    override func fillBackgroundRectArray(
      _ rects: UnsafePointer<CGRect>, count: Int, forCharacterRange range: NSRange, color: UIColor
    ) {
      color.setFill()
      guard let storage = textStorage else { return }
      let glyphs = glyphRange(forCharacterRange: range, actualCharacterRange: nil)
      enumerateLineFragments(forGlyphRange: glyphs) { line, _, container, lineGlyphs, _ in
        var part = self.characterRange(
          forGlyphRange: NSIntersectionRange(lineGlyphs, glyphs), actualGlyphRange: nil)
        // Code carried over to the next line would tint the rest of this one.
        while part.length > 0,
          (storage.string as NSString).character(at: NSMaxRange(part) - 1) == 32
        {
          part.length -= 1
        }
        guard part.length > 0 else { return }
        let box = self.boundingRect(
          forGlyphRange: self.glyphRange(forCharacterRange: part, actualCharacterRange: nil),
          in: container)
        let last = line.maxY > self.usedRect(for: container).maxY - 1
        UIBezierPath(
          roundedRect: CGRect(
            x: box.minX, y: box.minY, width: box.width,
            height: box.height - (last ? 0 : ReplyText.lineSpacing)),
          cornerRadius: 3
        ).fill()
      }
    }
  }

  final class ReplyUITextView: UITextView {
    private var shown: NSAttributedString?
    private var heights: [CGFloat: CGFloat] = [:]

    init() {
      let storage = NSTextStorage()
      let layout = ReplyLayoutManager()
      let container = NSTextContainer()
      storage.addLayoutManager(layout)
      layout.addTextContainer(container)
      super.init(frame: .zero, textContainer: container)
      isEditable = false
      isScrollEnabled = false
      backgroundColor = .clear
      textContainerInset = .zero
      container.lineFragmentPadding = 0
      linkTextAttributes = [.foregroundColor: UIColor(AppTheme.link)]
      textDragInteraction?.isEnabled = false
      setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    }
    required init?(coder: NSCoder) { nil }

    func show(_ text: NSAttributedString) {
      guard text !== shown else { return }
      let selection = selectedRange
      shown = text
      heights = [:]
      textStorage.setAttributedString(text)
      // More of the reply arriving leaves what is selected selected.
      if selection.length > 0, NSMaxRange(selection) <= textStorage.length {
        selectedRange = selection
      }
    }
    func height(for width: CGFloat) -> CGFloat {
      if let known = heights[width] { return known }
      let height = sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        .rounded(.up)
      heights[width] = height
      return height
    }
  }
#endif
