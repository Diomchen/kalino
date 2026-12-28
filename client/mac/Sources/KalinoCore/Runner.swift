import Foundation

extension App {
    /// The core the app the user opened runs (Kalino.app, MacDesktop): the one it finds (App.core) when that is of the
    /// app's version or later, or says no version; else, when the app carries Kalino's package (the disk image's),
    /// Kalino installed from it first (its install.sh, told KALINO_PACKAGE: nothing downloaded, the user's settings as
    /// they are, the user's command linked to the core it puts in place, and Kalino.app recorded where it lives), then
    /// that core (App.installs). A core of the app's own version, or of none said, that ends refusing how the app
    /// starts it (Child) is an earlier build of that version: Kalino is installed from the package then too, and the
    /// core it put in place run. One install at most each time the app runs. Opened where it cannot stay (on the disk
    /// image, or where macOS moved it to run it: `away`), the app asks to be moved to Applications before it installs
    /// anything. The core runs as a child started again each time it ends, unless it refuses how the app starts it
    /// (Child). Each change is told (`told`), and each core given to `running` once it runs; from any thread, begin off
    /// the main one (it asks the core its version).
    public final class Runner: @unchecked Sendable {
        private let start: Start
        private let program: String
        private let home: String
        private let app: URL?
        private let mine: String
        private let away: Bool
        private let temp: URL
        private let lock = NSLock()
        private var install: Child?
        private var child: Child?
        private var words: [String] = []
        private var stopped = false
        private var theirs: String?                     // the version the core found first said (nil: none there)
        private var installed = false                   // an install from the package began, this time the app runs
        public var told: (() -> Void)?
        public var running: ((Child) -> Void)?

        /// For the app's `start`, its agent at `program`, what this Mac keeps in `home`; the app's bundle (`app`, nil
        /// for an agent of no app) of version `mine`, opened `away` or not; its package copied into `temp` to install.
        public init(start: Start, program: String, home: String, app: URL?, version mine: String, away: Bool,
                    temp: URL) {
            (self.start, self.program, self.home, self.app, self.mine, self.away, self.temp)
                = (start, program, home, app, mine, away, temp)
        }

        /// The install from the app's package, once it has begun.
        public var setUp: Child? {
            lock.withLock { install }
        }

        /// The core, once it runs.
        public var core: Child? {
            lock.withLock { child }
        }

        /// How it stands, for the window: whether the core runs, and the last lines of the core, else of the install,
        /// else the app's own word.
        public var standing: (running: Bool, lines: [String]) {
            let (c, i, w) = lock.withLock { (child, install, words) }
            return (c?.running ?? false, (c ?? i)?.lines ?? w)
        }

        public func begin() {
            let found = start.core(program: program, home: home)
            let theirs = FileManager.default.isExecutableFile(atPath: found) ? App.version(of: found) ?? "" : nil
            lock.withLock { self.theirs = theirs }
            if !setUp(refused: false) {
                run()
            }
        }

        /// Kalino installed from the app's package when App.installs says so for the core found first, the core run
        /// having `refused` how the app starts it or not, unless an install began already this time the app runs; then
        /// the core it put in place run. Whether it began so (or asked to be moved first); not when the package could
        /// not be copied, nor when an install is not for it.
        private func setUp(refused: Bool) -> Bool {
            let (theirs, before) = lock.withLock { (self.theirs, installed) }
            guard let app, !before,
                  App.installs(theirs: theirs, mine: mine, carries: App.carried(by: app) != nil, refused: refused) else {
                return false
            }
            lock.withLock { installed = true }
            if away {
                lock.withLock { (child, words) = (nil, [Lang.tr("Move Kalino to Applications, then open it there")]) }
                told?()
                return true
            }
            guard let folder = (try? App.package(of: app, in: temp)) ?? nil else {
                try? FileManager.default.removeItem(at: temp)
                return false
            }
            let (sh, arguments, environment) = App.installing(folder, environment: start.environment)
            let setUp = Child(program: sh, arguments: arguments, environment: environment, once: true)
            setUp.changed = { [weak self] _ in self?.told?() }
            setUp.finished = { [weak self] status in
                guard let self else {
                    return
                }
                try? FileManager.default.removeItem(at: temp)
                if status == 0 {
                    run()
                } else {
                    told?()
                }
            }
            guard lock.withLock({ () -> Bool in
                (install, child) = (setUp, nil)                 // the install's lines are the ones shown now
                return !stopped
            }) else {
                return true
            }
            setUp.start()
            return true
        }

        /// The core it finds now (after an install, the one put in place), started as the app starts it. When it ends
        /// refusing that, Kalino is installed from the app's package if that is for it (setUp).
        private func run() {
            let core = Child(program: start.core(program: program, home: home),
                             arguments: App.arguments(url: start.url, tokenFile: start.tokenFile),
                             environment: start.environment)
            core.changed = { [weak self, weak core] running in
                guard let self else {
                    return
                }
                if !running && core?.refusing == true && setUp(refused: true) {
                    return
                }
                told?()
            }
            guard lock.withLock({ () -> Bool in
                child = core
                return !stopped
            }) else {
                return
            }
            core.start()
            told?()
            running?(core)
        }

        /// Stop the install and the core, and start neither again (the app quits).
        public func stop() {
            let (i, c) = lock.withLock { () -> (Child?, Child?) in
                stopped = true
                return (install, child)
            }
            i?.stop()
            c?.stop()
        }
    }
}
