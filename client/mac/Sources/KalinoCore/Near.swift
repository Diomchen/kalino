import Foundation

/// What GET /near asks: a point and a reach around it, in points, and how long the reading may take.
public struct NearAsk: Equatable {
    /// How long a reading may take when the asker does not say: 150 ms.
    public static let budget = 0.15
    /// The longest a reading may take, whatever is asked: the agent does nothing else meanwhile.
    public static let longest = 5.0
    /// The elements a reading may visit a second of its budget: 600 in the 150 ms it has when the asker does not say.
    public static let pace = 4000.0

    public var x = -1.0, y = -1.0
    public var reach = 0.0
    public var budget = NearAsk.budget                // seconds

    public init(x: Double, y: Double, reach: Double, budget: Double = NearAsk.budget) {
        (self.x, self.y, self.reach, self.budget) = (x, y, reach, budget)
    }

    /// From the query: x, y and reach in points, budget in milliseconds (none, or one that is not a number: 150 ms;
    /// at most `longest`). A reach is at least 0 and at most a million points, far past any screen.
    public init(_ query: [String: String]) {
        let number = { (k: String) in Double(query[k] ?? "").flatMap { $0.isFinite ? $0 : nil } }
        x = number("x") ?? -1
        y = number("y") ?? -1
        reach = min(max(number("reach") ?? 0, 0), 1_000_000)
        if let ms = number("budget") {
            budget = min(max(ms, 0), NearAsk.longest * 1000) / 1000
        }
    }

    /// The elements a reading may visit: as many as its budget could read at `pace`, so the time is what stops a
    /// reading of a whole window, and no fewer than the 600 a reading of the default 150 ms visits.
    public var limit: Int {
        max(600, Int(budget * NearAsk.pace))
    }

    /// The square within reach of the point.
    public var square: CGRect {
        CGRect(x: x - reach, y: y - reach, width: 2 * reach, height: 2 * reach)
    }

    /// What of the screen lies within reach of the point; nil when none does.
    public func area(on screen: CGRect) -> CGRect? {
        overlap(square, screen)
    }

    /// Whether the whole screen lies within reach: a reach as long as the screen's diagonal does, from anywhere on
    /// it. Then the front window is read whole.
    public func whole(_ screen: CGRect) -> Bool {
        let s = square
        return s.minX <= screen.minX && s.minY <= screen.minY && s.maxX >= screen.maxX && s.maxY >= screen.maxY
    }
}

/// The part two boxes have in common; nil when it has no area (boxes that only touch have none).
public func overlap(_ a: CGRect, _ b: CGRect) -> CGRect? {
    let x0 = max(a.minX, b.minX), y0 = max(a.minY, b.minY), x1 = min(a.maxX, b.maxX), y1 = min(a.maxY, b.maxY)
    return x0 < x1 && y0 < y1 ? CGRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0) : nil
}

/// What a reading of the controls near a point found: [{"role", "label", "value", "frame": {"x", "y", "w", "h"}}],
/// in points, and whether it stopped before it had read all of them (partial): at its limit or out of its budget.
public struct Nearby {
    public var found: [[String: Any]]
    public var partial: Bool

    public init(found: [[String: Any]] = [], partial: Bool = false) {
        (self.found, self.partial) = (found, partial)
    }

    /// One element of a tree of controls (an app's accessibility tree, a stand-in's) as a reading sees it.
    public struct Element<Node> {
        public var role: String
        public var label: String
        public var value: String
        public var frame: CGRect?            // nil: it has no extent; it is read through
        public var selected: Bool            // a menu bar item or a menu item: its menu is open
        public var children: [Node]

        public init(role: String, label: String = "", value: String = "", frame: CGRect?, selected: Bool = false,
                    children: [Node] = []) {
            (self.role, self.label, self.value, self.frame, self.selected, self.children) =
                (role, label, value, frame, selected, children)
        }
    }

    /// Roles whose element shows what it holds only inside its frame: what of that lies outside is scrolled away.
    public static let clipping: Set<String> = ["AXWindow", "AXSheet", "AXDrawer", "AXScrollArea", "AXWebArea", "AXMenu",
                                               "AXPopover"]
    /// Roles whose element lies above what holds it, on the screen anywhere (an open menu, a popover, a sheet, a
    /// tooltip): what holds it does not cut it.
    public static let floating: Set<String> = ["AXWindow", "AXSheet", "AXDrawer", "AXMenu", "AXPopover", "AXHelpTag"]

    /// Roles whose element holds its menu open only while it is selected: a closed menu stays in the tree, its frames
    /// no longer where it shows.
    public static let opening: Set<String> = ["AXMenuBarItem", "AXMenuItem"]

    /// Where a reading of the whole front window starts, what lies on top first: the menus open from the app's menu
    /// bar (a selected menu bar item's), the menus it holds itself (a context menu), the popovers and sheets it holds
    /// beside its windows, then `window`, its focused window. `app`: what the app holds (its menu bar, its children,
    /// its windows), each element read once whatever it is listed under (`same` tells).
    public static func front<Node>(app: [Node], window: Node?, same: (Node, Node) -> Bool,
                                   element: (Node) -> Element<Node>?) -> [Node] {
        var looked: [Node] = [], menus: [Node] = [], popups: [Node] = []
        for node in app where !looked.contains(where: { same($0, node) }) {
            looked.append(node)
            guard let e = element(node) else {
                continue
            }
            switch e.role {
            case "AXMenuBar":
                for item in e.children {
                    if let i = element(item), i.selected {
                        menus += i.children
                    }
                }
            case "AXMenu":
                menus.append(node)
            case "AXPopover", "AXSheet":
                popups.append(node)
            default:
                break                            // its windows: the focused one is read whole, the others not
            }
        }
        var roots: [Node] = []
        for node in menus + popups + (window.map { [$0] } ?? []) where !roots.contains(where: { same($0, node) }) {
            roots.append(node)
        }
        return roots
    }

    /// An element a walk found: the node it is, as it was read, and the part of it shown.
    public struct Seen<Node> {
        public var node: Node
        public var element: Element<Node>
        public var shown: CGRect
    }

    /// The orders a walk reads in. Breadth first: level by level, what is highest first (/near). As a screen reader
    /// reads: each element, then all it holds, then what follows it, so a window from its top down and a web page in
    /// the order its text runs (the list, which a cut then ends at the bottom of the page, wherever its controls lie
    /// in the tree: Google's calculator keys are among the deepest of its page).
    public enum Order {
        case breadth, reading
    }

    /// The walk every reading of the controls makes, for /near (read) and for the list that goes with each screenshot
    /// (Controls): from `roots`, in their order, then in `order`. An element whose shown part (its frame cut to
    /// `screen` and to the frames of the clipping elements holding it) lies outside `area` is passed over with all it
    /// holds; a menu held by a menu item or a menu bar item that is not selected is shut, and passed over too. What it
    /// `keeps` (what says something: a label or a value, unless asked otherwise) is found, with its shown part; `keeps`
    /// is told whether the element lies inside one that `says` what it holds (its label has their words: a named
    /// link). At most `limit` elements are visited and `most` found, for at most `budget` seconds after `start` (on
    /// `clock`); partial when any of these stopped the walk before its end.
    public static func walk<Node>(from roots: [Node], in area: CGRect, screen: CGRect, limit: Int, most: Int = .max,
                                  budget: Double, start: Double, clock: () -> Double = monotonic,
                                  order: Order = .breadth,
                                  says: (Element<Node>) -> Bool = { _ in false },
                                  keeps: (Element<Node>, Bool) -> Bool = { e, _ in
                                      !e.label.isEmpty || !e.value.isEmpty
                                  },
                                  element: (Node) -> Element<Node>?) -> (seen: [Seen<Node>], partial: Bool) {
        typealias Waiting = (node: Node, clip: CGRect, shut: Bool, said: Bool)
        let first: [Waiting] = roots.map { (node: $0, clip: screen, shut: false, said: false) }
        var queue: [Waiting] = order == .reading ? first.reversed() : first      // read from the end, or from `next`
        var next = 0
        var visited = 0
        var seen: [Seen<Node>] = []
        while next < queue.count && visited < limit && seen.count < most && clock() - start < budget {
            let (node, held, shut, said) = order == .reading ? queue.removeLast() : queue[next]
            if order == .breadth {
                next += 1
            }
            visited += 1
            guard let e = element(node), !(shut && e.role == "AXMenu") else {
                continue
            }
            let clip = floating.contains(e.role) ? screen : held
            var shown: CGRect?
            if let frame = e.frame {
                guard let s = overlap(frame, clip), overlap(s, area) != nil else {
                    continue                     // nor what it holds: off the screen, scrolled away or out of reach
                }
                shown = s
            }
            let inner = clipping.contains(e.role) ? shown ?? clip : clip
            let shuts = opening.contains(e.role) && !e.selected
            let quiet = said || says(e)
            let under = e.children.map { (node: $0, clip: inner, shut: shuts, said: quiet) }
            queue.append(contentsOf: order == .reading ? under.reversed() : under)
            guard let shown, keeps(e, said) else {
                continue
            }
            seen.append(Seen(node: node, element: e, shown: shown))
        }
        return (seen, next < queue.count)
    }

    /// What says something (a label or a value) inside `area`, as the walk reads it from `roots`, each with its shown
    /// part as its frame.
    public static func read<Node>(from roots: [Node], in area: CGRect, screen: CGRect, limit: Int, budget: Double,
                                  start: Double, clock: () -> Double = monotonic,
                                  element: (Node) -> Element<Node>?) -> Nearby {
        let (seen, partial) = walk(from: roots, in: area, screen: screen, limit: limit, budget: budget, start: start,
                                   clock: clock, element: element)
        return Nearby(found: seen.map { s in
            ["role": s.element.role, "label": s.element.label, "value": s.element.value, "frame": box(s.shown)]
        }, partial: partial)
    }

    /// A frame as the agent's answers give it: {"x", "y", "w", "h"}, in points.
    public static func box(_ f: CGRect) -> [String: Any] {
        ["x": Double(f.minX), "y": Double(f.minY), "w": Double(f.width), "h": Double(f.height)]
    }
}
