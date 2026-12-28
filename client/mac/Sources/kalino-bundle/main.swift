// kalino-bundle: Kalino.app built whole for a release, on a Mac (the release's packaging runs it, then signs the app):
//
//     kalino-bundle --agent PATH --ui DIR --version V --languages FILE --out APP [--package DIR]
//
// It draws the icon, writes the Info.plist and what the Mac says the microphone is for in each language of the
// languages file, and copies the agent, the window's page and, for the disk image's app, the package's other files
// (Bundling). A build tool: it opens no window and asks nothing of the Mac.
import Foundation
#if os(macOS)
import KalinoMac
#endif

func fail(_ why: String) -> Never {
    FileHandle.standardError.write(Data((why + "\n").utf8))
    exit(2)
}

var given: [String: String] = [:]
var args = CommandLine.arguments.dropFirst().makeIterator()
while let a = args.next() {
    guard ["--agent", "--ui", "--version", "--languages", "--out", "--package"].contains(a), let v = args.next() else {
        fail("kalino-bundle --agent PATH --ui DIR --version V --languages FILE --out APP [--package DIR]")
    }
    given[a] = v
}
guard let agent = given["--agent"], let ui = given["--ui"], let version = given["--version"],
      let languages = given["--languages"], let out = given["--out"] else {
    fail("kalino-bundle --agent PATH --ui DIR --version V --languages FILE --out APP [--package DIR]")
}
#if os(macOS)
do {
    try Bundling.build(agent: agent, ui: ui, version: version, languages: languages, package: given["--package"],
                       into: URL(fileURLWithPath: out))
} catch {
    fail("Kalino.app was not built: \(error)")
}
#else
fail("kalino-bundle builds a Mac's app, on a Mac")
#endif
