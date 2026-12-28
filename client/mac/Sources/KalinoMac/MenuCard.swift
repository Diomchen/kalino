#if os(macOS)
import AppKit
import KalinoCore

/// Lines at the top of a menu that say how things stand: each an icon in its colour and words beside it, drawn as a
/// view (a menu item's own title comes out grey when it does nothing, and does not wrap).
enum MenuCard {
    static let width: CGFloat = 330

    /// An SF Symbol in `color`, `size` points; a filled circle or triangle with its mark in white on it.
    static func icon(_ name: String, _ color: NSColor, size: CGFloat = 14) -> NSImage? {
        let filled = name.hasSuffix("circle.fill") || name.hasSuffix("triangle.fill")
        let config = NSImage.SymbolConfiguration(pointSize: size, weight: .medium)
            .applying(NSImage.SymbolConfiguration(paletteColors: filled ? [.white, color] : [color]))
        return NSImage(systemSymbolName: name, accessibilityDescription: nil)?.withSymbolConfiguration(config)
    }

    struct Row {
        var symbol: String
        var color: NSColor
        var text: String
        var bold = false
        var small = false
    }

    static func item(_ rows: [Row]) -> NSMenuItem {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 7
        stack.edgeInsets = NSEdgeInsets(top: 6, left: 14, bottom: 6, right: 14)
        stack.translatesAutoresizingMaskIntoConstraints = false
        for r in rows {
            let icon = NSImageView()
            icon.image = MenuCard.icon(r.symbol, r.color, size: r.small ? 12 : 14)
            icon.translatesAutoresizingMaskIntoConstraints = false
            icon.setContentHuggingPriority(.required, for: .horizontal)
            let words = NSTextField(wrappingLabelWithString: r.text)
            words.font = r.bold ? .systemFont(ofSize: 13, weight: .semibold) : .systemFont(ofSize: r.small ? 11.5 : 12.5)
            words.textColor = r.small ? .secondaryLabelColor : .labelColor
            words.preferredMaxLayoutWidth = width - 28 - 26
            words.translatesAutoresizingMaskIntoConstraints = false
            let line = NSStackView(views: [icon, words])
            line.orientation = .horizontal
            line.alignment = .top
            line.spacing = 8
            NSLayoutConstraint.activate([
                icon.widthAnchor.constraint(equalToConstant: 18),
                words.widthAnchor.constraint(equalToConstant: width - 28 - 26),
            ])
            stack.addArrangedSubview(line)
        }
        let box = NSView()
        box.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: box.topAnchor),
            stack.leadingAnchor.constraint(equalTo: box.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: box.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: box.bottomAnchor),
            box.widthAnchor.constraint(equalToConstant: width),
        ])
        box.frame = NSRect(x: 0, y: 0, width: width, height: box.fittingSize.height)
        let item = NSMenuItem()
        item.view = box
        return item
    }
}
#endif
