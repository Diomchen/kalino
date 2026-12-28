#if os(macOS)
import AppKit

/// A panel that takes the keyboard only once the user clicks in it (to select the words in a bubble, say, or to type
/// in the window's page), and that gives up the right when it loses the keyboard: brought to the front, or as the app
/// starts, it never takes it.
final class KeylessPanel: NSPanel {
    private var clicked = false

    override var canBecomeKey: Bool {
        clicked
    }

    override func sendEvent(_ event: NSEvent) {
        if [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains(event.type) {
            clicked = true
        }
        super.sendEvent(event)
    }

    override func resignKey() {
        super.resignKey()
        clicked = false
    }
}
#endif
