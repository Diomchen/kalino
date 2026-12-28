#if os(macOS)
import AppKit
import CoreServices
import Foundation
import ImageIO
import KalinoCore
import UniformTypeIdentifiers

/// Kalino.app built whole as a release is packaged (kalino-bundle runs it, on a Mac, before the app is signed): the
/// agent, the window's page, an icon drawn from Kalino's mark, its Info.plist and what the Mac says the microphone is
/// for in each language of the languages file; the disk image's app the whole package too (Contents/Resources/package),
/// to install from on its first start.
public enum Bundling {
    /// The app at `app`, made anew: the agent at `agent`, the page in `ui`, of version `version`, its words from the
    /// languages file at `languages`, and the package's other files from `package` when given.
    public static func build(agent: String, ui: String, version: String, languages: String, package: String?,
                             into app: URL) throws {
        let fm = FileManager.default
        let contents = app.appendingPathComponent("Contents")
        let programs = contents.appendingPathComponent("MacOS")
        let resources = contents.appendingPathComponent("Resources")
        try fm.createDirectory(at: programs, withIntermediateDirectories: true)
        try fm.createDirectory(at: resources, withIntermediateDirectories: true)
        try fm.copyItem(at: URL(fileURLWithPath: agent).resolvingSymlinksInPath(),
                        to: programs.appendingPathComponent(AppBundle.program))
        try fm.copyItem(at: URL(fileURLWithPath: ui).resolvingSymlinksInPath(),
                        to: resources.appendingPathComponent("ui"))
        if let package {
            try fm.copyItem(at: URL(fileURLWithPath: package).resolvingSymlinksInPath(),
                            to: resources.appendingPathComponent(AppBundle.package))
        }
        try PropertyListSerialization.data(fromPropertyList: AppBundle.info(version: version), format: .xml, options: 0)
            .write(to: contents.appendingPathComponent("Info.plist"))
        try Data("APPL????".utf8).write(to: contents.appendingPathComponent("PkgInfo"))
        try fm.copyItem(at: URL(fileURLWithPath: languages).resolvingSymlinksInPath(),   // the app's own lines, opened
                        to: resources.appendingPathComponent(Lang.bundled + ".json"))   // before the core starts it
        let words = Lang(file: languages)
        for (code, locale) in locales(languages) where code != Lang.source {
            let folder = resources.appendingPathComponent("\(locale).lproj")
            try fm.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data(AppBundle.strings(hearing: words.tr(in: code, AppBundle.hearing)).utf8)
                .write(to: folder.appendingPathComponent("InfoPlist.strings"))
        }
        try icon(to: resources.appendingPathComponent(AppBundle.icon + ".icns"))
    }

    /// Each language of the languages file at `path` and the locale its folder of words goes by (its "locale").
    static func locales(_ path: String) -> [(code: String, locale: String)] {
        let file = (try? Data(contentsOf: URL(fileURLWithPath: path)))
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: [String: Any]] } ?? [:]
        return file.keys.sorted().map { ($0, file[$0]?["locale"] as? String ?? $0) }
    }

    /// The app's icon: Kalino's mark in its colours, as its site has it, on a dark blue square with round corners, at
    /// every size a Mac shows an app's icon at.
    static func icon(to file: URL) throws {
        guard let out = CGImageDestinationCreateWithURL(file as CFURL, UTType.icns.identifier as CFString, 6, nil)
        else {
            throw AgentError.unable("cannot write \(file.path)")
        }
        for side in [16, 32, 128, 256, 512, 1024] {
            guard let picture = drawn(side) else {
                throw AgentError.unable("cannot draw the icon")
            }
            CGImageDestinationAddImage(out, picture, nil)
        }
        guard CGImageDestinationFinalize(out) else {
            throw AgentError.unable("cannot write \(file.path)")
        }
    }

    /// The icon `side` pixels square: the square inset as a Mac's own icons are (a tenth of each side), its mark four
    /// fifths of its width.
    private static func drawn(_ side: Int) -> CGImage? {
        guard let g = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
            return nil
        }
        let s = CGFloat(side), inset = s * 0.1, square = CGRect(x: inset, y: inset, width: s - 2 * inset,
                                                                  height: s - 2 * inset)
        g.saveGState()
        g.addPath(CGPath(roundedRect: square, cornerWidth: square.width * 0.225, cornerHeight: square.width * 0.225,
                         transform: nil))
        g.clip()
        let blue = Mark.colours.square
        if let fall = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
                                 colors: [blue.top, blue.bottom] as CFArray, locations: [0, 1]) {
            g.drawLinearGradient(fall, start: CGPoint(x: 0, y: square.maxY), end: CGPoint(x: 0, y: square.minY),
                                 options: [])
        }
        g.restoreGState()
        let wide = square.width * 0.8, high = wide * Mark.box.height / Mark.box.width
        Mark.paint(in: g, CGRect(x: (s - wide) / 2, y: (s - high) / 2, width: wide, height: high))
        return g.makeImage()
    }
}

/// Kalino.app put in place on this Mac by the agent of an install: the app it is the program of (built and signed as
/// the release was packaged), where Kalino.app lives (AppBundle.place: unchanged, the one place that does it), and made
/// known to the Mac (Launch Services). The installer runs it (kalino-agent --place-app), the agent at its start in a
/// terminal (an update by an older installer, or by uv or pipx, leaves it to the new version's agent), and the app,
/// for a core newer than itself.
public enum Placing {
    /// Put the app the agent at `agent` is the program of where Kalino.app lives, to run the core at `core`; `register`
    /// it with the Mac. Into `folder` when given (a check). The line that says it, or nil when the app there stays.
    public static func place(agent: String, core: String, into folder: URL? = nil, register: Bool = true) throws
        -> String? {
        guard let app = App.bundle(of: agent) else {
            throw AgentError.unable("\(agent) is the program of no Kalino.app")
        }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        guard let there = try AppBundle.place(app: app, core: core, home: home,
                                              environment: ProcessInfo.processInfo.environment, into: folder) else {
            return nil
        }
        if register {
            LSRegisterURL(there as CFURL, true)
        }
        let within = there.deletingLastPathComponent().path
        let shown = within.hasPrefix(home) ? "~" + within.dropFirst(home.count) : Substring(within)
        return Lang.tr("Kalino.app is now in {folder}", ["folder": String(shown)])
    }

    /// The program of the process `pid`, its links followed; nil for none.
    static func program(of pid: pid_t) -> String? {
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let n = proc_pidpath(pid, &path, UInt32(path.count))
        return n > 0 ? String(cString: path) : nil
    }
}
#endif
