import Foundation

/// The user's language and the agent's own lines in it. The code is written in English; every line in another
/// language is in the core's languages file (crates/languages.json), under that language and keyed by its English: the
/// file the core names in KALINO_TEXTS when it starts the agent, else the app's own copy (Kalino.app's Resources, for
/// the app the user opened, which starts the core), else none (English). The language is the one the core speaks: its
/// KALINO_LANG where it started the agent; where the app starts the core, the one the core says in its settings (use),
/// kept for the app's next start, and until the core first says, the system's first that the file has. The core's
/// lines (its status, the conversation, the models in the menu) come already in the user's language; only the agent's
/// own are put through here.
public struct Lang {
    public static let source = "en"                    // the language the code is written in, the file's keys
    /// The app's copy of the languages file, by its name in its Resources.
    public static let bundled = "languages"
    public static let shared = Lang(file: ProcessInfo.processInfo.environment["KALINO_TEXTS"]
                                    ?? Bundle.main.path(forResource: bundled, ofType: "json") ?? "")
    private static let kept = "language"               // the defaults' key of the language the core last said
    private static let lock = NSLock()
    nonisolated(unsafe) private static var picked = shared.pick(
        ProcessInfo.processInfo.environment["KALINO_LANG"] ?? UserDefaults.standard.string(forKey: kept) ?? "",
        Locale.preferredLanguages.first ?? "")

    /// The language now.
    public static var code: String {
        lock.withLock { picked }
    }

    /// The language the core speaks now, from its settings: kept, and whether it is another than before.
    @discardableResult
    public static func use(_ language: String) -> Bool {
        let code = shared.pick(language)
        let changed = lock.withLock { () -> Bool in
            defer { picked = code }
            return picked != code
        }
        UserDefaults.standard.set(code, forKey: kept)
        return changed
    }

    private struct Language: Decodable {             // a language's part of the file: the agent reads its lines
        var lines: [String: String]?
    }

    public let languages: Set<String>
    private let lines: [String: [String: String]]      // language -> English line -> the line in that language

    /// The languages file at `path`: English alone when there is none there.
    public init(file path: String) {
        let file = FileManager.default.contents(atPath: path)
            .flatMap { try? JSONDecoder().decode([String: Language].self, from: $0) } ?? [:]
        languages = Set([Lang.source] + file.keys)
        lines = file.mapValues { $0.lines ?? [:] }
    }

    /// The language of the first setting that names one the file has ("zh" of "zh-Hans-CN" or "zh_CN.UTF-8").
    public func pick(_ settings: String...) -> String {
        settings.lazy.map { String($0.lowercased().split(whereSeparator: { "_.-@".contains($0) }).first ?? "") }
            .first { languages.contains($0) } ?? Lang.source
    }

    /// Every line the file has in the language `code` names, keyed by its English: none for English (the window's page
    /// puts its own lines through them).
    public func texts(in code: String) -> [String: String] {
        lines[code] ?? [:]
    }

    /// A line in the language `code` names, its {names} filled in.
    public func tr(in code: String, _ line: String, _ values: [String: String] = [:]) -> String {
        var out = lines[code]?[line] ?? line
        for (name, value) in values {
            out = out.replacingOccurrences(of: "{\(name)}", with: value)
        }
        return out
    }

    /// A line in the user's language, its {names} filled in.
    public static func tr(_ line: String, _ values: [String: String] = [:]) -> String {
        shared.tr(in: code, line, values)
    }
}
