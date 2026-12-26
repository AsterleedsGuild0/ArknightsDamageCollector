import AppKit
import Foundation

func sleeper() throws -> Process {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/bin/sleep")
    process.arguments = ["30"]
    process.standardInput = FileHandle.nullDevice
    process.standardOutput = FileHandle.nullDevice
    process.standardError = FileHandle.nullDevice
    try process.run()
    return process
}

func stop(_ process: Process) {
    if process.isRunning { process.terminate() }
    process.waitUntilExit()
}

do {
    _ = NSApplication.shared
    NSApp.setActivationPolicy(.prohibited)
    let game = try sleeper()
    defer { stop(game) }
    let app = DPSApp(chinese: true)
    app.gameProcess = game
    app.monitoring = false
    app.pauseButton.title = "继续采集"
    app.blockedPID = game.processIdentifier
    app.failures = 3
    app.retryAfter = Date().addingTimeInterval(60)
    app.launchError = "Previous failure"
    let retryAfter = app.retryAfter
    let generation = app.generation

    // Exercise the actual button action, using only a process owned by this test.
    app.start()
    app.start()
    try checked(!app.monitoring, "Showing an existing game must preserve pause")
    try checked(app.pauseButton.title == "继续采集", "The button must still offer resume")
    try checked(app.status.stringValue == "已暂停采集", "Paused status must remain visible")
    try checked(app.startButton.title == "显示游戏", "An existing game must offer show instead of launch")
    try checked(app.reader == nil, "Showing a game must not create a reader")
    try checked(app.generation == generation, "Showing a game must not restart a collection session")
    try checked(app.blockedPID == game.processIdentifier && app.failures == 3,
                "Showing a game must preserve blocked state and failure count")
    try checked(app.retryAfter == retryAfter && app.launchError == "Previous failure",
                "Showing a game must preserve retry timing and failure details")
    try checked(ExistingRuntime.attempts == 0, "Showing an existing game must not discover another client")

    app.monitoring = true
    app.pauseButton.title = "暂停采集"
    app.status.stringValue = "Existing collection error"
    app.start()
    try checked(app.monitoring, "Showing a game must preserve active collection preference")
    try checked(app.status.stringValue == "Existing collection error",
                "Showing a game must not replace an error with a success status")
    try checked(app.blockedPID == game.processIdentifier && app.failures == 3,
                "Showing a game must not implicitly retry a blocked reader")

    let reader = try sleeper()
    defer { stop(reader) }
    app.reader = reader
    app.toggleMonitoring()
    reader.waitUntilExit()
    try checked(!app.monitoring && app.pauseButton.title == "继续采集",
                "Pause must update the collection preference and button")
    try checked(!reader.isRunning, "Pause must stop the owned reader")
    try checked(game.isRunning, "Pause must leave the game process running")
    try checked(app.generation != generation, "Pause must invalidate callbacks from the old session")
    try checked(ExistingRuntime.attempts == 0, "UI control tests must never access a real client")
    let sample = Sample(status: "live", reason: nil, layout: "macos-copy-ios-2.8.01", battle_token: "test",
                        frame: 10, game_seconds: 2, ended: 0,
                        operators: ["char_example": Damage(physical: 200, arts: 0, true_damage: 0, elemental: 0)], observed_epoch: 1)
    let english = DPSApp(chinese: false)
    try checked(english.startButton.title == "Launch game" && english.status.stringValue == "Ready", "English launch labels")
    try english.accept(sample)
    try checked(english.totals.stringValue.contains("Attribution unknown"), "English totals disclose unverified attribution")
    try checked(english.totals.stringValue.contains("Group 1") && english.totals.stringValue.contains("Avg. DPS"),
                "The AppKit summary uses the selected language")
    english.toggleMonitoring()
    try checked(english.pauseButton.title == "Resume" && english.status.stringValue == "Collection paused", "English pause labels")
    var prep = sample; prep.battle_active = false
    let ignored = try app.accept(prep)
    try checked(ignored == nil && app.history.current == nil && app.sourceStatus == "waiting",
                "Preparation rows must not start a round in the fallback UI")
    try app.accept(sample)
    try checked(app.totals.stringValue.contains("归属未验证"), "Chinese totals disclose unverified attribution")
    try checked(app.totals.stringValue.contains("200.00") && app.totals.stringValue.contains("100.00"), "Real-time rendering uses cumulative damage and game-time DPS")
    try checked(app.sortedIDs == ["char_example"], "Live rows are displayed")
    var ended = sample; ended.ended = 1
    try app.accept(ended)
    try checked(app.totals.stringValue.contains("已结束"), "Confirmed ended frame is distinguished from last observation")
    var next = sample; next.battle_token = "next"; next.frame = 1; next.game_seconds = 1
    next.operators?["char_example"]?.physical = 50
    try app.accept(next)
    try checked(app.totals.stringValue.contains("第 2 组") && app.totals.stringValue.contains("50.00"), "Next round does not add the previous round")
    let stall = DPSApp(chinese: false)
    stall.selectClient(game.processIdentifier + 1)
    stall.blockedPID = stall.activePID; stall.failures = 3
    stall.selectClient(game.processIdentifier + 1)
    try checked(stall.blockedPID == stall.activePID && stall.failures == 3, "Reselecting a blocked client preserves its failure")
    stall.selectClient(game.processIdentifier)
    try checked(stall.blockedPID == nil && stall.failures == 0, "A replacement client has independent health reporting")
    stall.reader = game; stall.monitoring = true
    try stall.accept(sample)
    var second = sample; second.frame = 11; second.game_seconds = 3
    second.operators?["char_example"]?.physical = 300
    try stall.accept(second)
    try checked(stall.history.recentDPS() == 100, "Measured rates before clock stall")
    stall.lastAdvance = ProcessInfo.processInfo.systemUptime - 4
    try stall.accept(second)
    try checked(stall.history.recentDPS() == nil && stall.status.stringValue.contains("clock stopped"),
                "Duplicate frames cannot keep stale rates alive")
    second.frame = 12; second.game_seconds = 4; second.operators?["char_example"]?.physical = 400
    try stall.accept(second)
    try checked(stall.history.recentDPS() == nil, "The first resumed sample only establishes a baseline")
    stall.reader = nil
    print("UI controls: 25 assertions passed; no game client or memory reader used")
} catch {
    fputs("UI control test failed: \(error.localizedDescription)\n", stderr)
    exit(1)
}
