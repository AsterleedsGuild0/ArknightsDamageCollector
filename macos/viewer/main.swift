import AppKit
import Foundation

do {
    let arguments = Array(CommandLine.arguments.dropFirst())
    if arguments == ["--self-test"] {
        try runReplayTests()
    } else if arguments.count == 2 && arguments[0] == "--inspect" {
        let document = try ReplayDocument.load(URL(fileURLWithPath: arguments[1]))
        let entries = document.groups.map { $0.last }
        let encoder = JSONEncoder(); encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        FileHandle.standardOutput.write(try encoder.encode(entries))
        print("")
    } else if arguments == ["--help"] {
        print("DPS Viewer: open JSONL v1 files from the File menu.\n--inspect <path>  Print the last snapshot of every group.\n--self-test       Run offline import tests.")
    } else if arguments.isEmpty {
        let application = NSApplication.shared
        let delegate = ReplayApp(); application.delegate = delegate
        withExtendedLifetime(delegate) { application.run() }
    } else {
        throw ReplayError.invalid("Unknown arguments; use --help")
    }
} catch {
    fputs("\(error.localizedDescription)\n", stderr); exit(1)
}
