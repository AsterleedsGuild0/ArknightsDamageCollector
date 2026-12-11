import AppKit
import Foundation
import Darwin

// Owns only this session's reader. The existing game and its data are never stopped or changed.
// All mutable state is confined to the main queue; pipe decoding and recording stay off it.
final class LiveSession {
    let history = DamageHistory()
    let resources: URL
    let captureDirectory: URL
    let names: LiveNames
    let publish: (LivePresentation) -> Void
    let clock: () -> Double
    var runtime: ExistingRuntime?
    var reader: Process?
    var gameProcess: Process?
    var timer: Timer?
    var generation = UUID()
    var activePID: pid_t?
    var blockedPID: pid_t?
    var retryAfter = Date.distantPast
    var failures = 0
    var monitoring = true
    var connected = false
    var closing = false
    var preparing = false
    var phase = "starting"
    var detail: String?
    var sourceStatus = "waiting"
    var lastReceived: Double?
    var lastAdvance: Double?
    var lastSample: Sample?
    var battleWasActive: Bool?
    var revision = 0
    var onClosed: (() -> Void)?

    init(resources: URL, captureDirectory: URL, names: LiveNames,
         clock: @escaping () -> Double = { ProcessInfo.processInfo.systemUptime },
         publish: @escaping (LivePresentation) -> Void) {
        self.resources = resources; self.captureDirectory = captureDirectory
        self.names = names; self.clock = clock; self.publish = publish
    }

    func emit() {
        revision += 1
        publish(livePresentation(history: history, phase: phase, detail: detail,
                                 revision: revision, observedAt: history.display.map { $0.last.observed_epoch * 1000 }, names: names))
    }

    @discardableResult func setPhase(_ value: String, _ reason: String? = nil) -> Bool {
        let changed = phase != value || detail != reason
        phase = value; detail = reason
        if changed { emit() }
        return changed
    }

    func start() {
        guard !preparing, !closing else { return }
        timer?.invalidate()
        preparing = true; emit()
        timer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            self?.pollGame(); self?.refreshHealth()
        }
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                let runtime = try ExistingRuntime.validate(resources: self.resources)
                DispatchQueue.main.async {
                    guard !self.closing else { return }
                    self.preparing = false; self.runtime = runtime
                    self.showGame(); self.pollGame()
                }
            } catch {
                DispatchQueue.main.async {
                    guard !self.closing else { return }
                    self.preparing = false; self.setPhase("error", error.localizedDescription)
                }
            }
        }
    }

    func showGame() {
        guard !closing, let runtime = runtime else { return }
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        if apps.count > 1 { setPhase("error", "Multiple existing clients are running."); return }
        if let app = apps.first {
            guard let url = app.bundleURL, runtime.matches(url) else {
                setPhase("error", "The running client path does not match the verified copy."); return
            }
            app.activate(options: [.activateAllWindows]); return
        }
        guard gameProcess?.isRunning != true else { return }
        let process = Process()
        process.executableURL = runtime.gameURL.appendingPathComponent("Arknights")
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice; process.standardError = FileHandle.nullDevice
        var environment = ProcessInfo.processInfo.environment
        environment["MTL_HUD_ENABLED"] = "0"; environment["MTL_HUD_LOG_ENABLED"] = "0"
        process.environment = environment
        process.terminationHandler = { [weak self] completed in
            DispatchQueue.main.async {
                guard let self = self, self.gameProcess === completed else { return }
                self.gameProcess = nil
                if completed.terminationStatus != 0 && !self.closing {
                    self.setPhase("error", "The existing client exited (\(completed.terminationStatus)).")
                }
            }
        }
        do {
            try process.run(); gameProcess = process
            if monitoring { setPhase("starting") }
        } catch { setPhase("error", error.localizedDescription) }
    }

    func pause() {
        monitoring = false; stopReader(); history.suspendRecent()
        if !setPhase("paused") { emit() }
    }

    func resume() {
        guard !closing else { return }
        monitoring = true; blockedPID = nil; failures = 0; retryAfter = .distantPast
        history.suspendRecent(); setPhase("starting")
        if runtime == nil { timer?.invalidate(); start() } else { showGame(); pollGame() }
    }

    func setLanguage(_ language: String) { names.language = language; emit() }

    func pollGame() {
        guard !closing, monitoring, !preparing, let runtime = runtime else { return }
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        guard apps.count == 1, let app = apps.first, let url = app.bundleURL else {
            if apps.count > 1 {
                stopReader(); history.disconnect(); battleWasActive = nil; setPhase("error", "Multiple existing clients are running.")
            } else if gameProcess?.isRunning != true {
                stopReader(); history.disconnect(); battleWasActive = nil; activePID = nil; blockedPID = nil
                if phase != "error" { setPhase("waitingGame") }
            }
            return
        }
        guard runtime.matches(url) else {
            stopReader(); setPhase("error", "The running client path does not match the verified copy."); return
        }
        let pid = app.processIdentifier
        if reader != nil {
            if activePID != pid { stopReader(); history.disconnect(); battleWasActive = nil }
            return
        }
        guard Date() >= retryAfter, blockedPID != pid else { return }
        if activePID != pid { history.disconnect(); battleWasActive = nil; activePID = pid; blockedPID = nil; failures = 0 }
        startReader(pid: pid, app: url)
    }

    func stopReader() {
        generation = UUID(); connected = false; history.suspendRecent()
        if let reader = reader, reader.isRunning { reader.terminate() }
    }

    func startReader(pid: pid_t, app: URL) {
        guard let runtime = runtime, runtime.matches(app) else { return }
        let process = Process(), pipe = Pipe(), token = UUID()
        generation = token
        process.executableURL = runtime.collectorURL
        process.arguments = [String(pid), app.path, "0", "500"]
        process.standardOutput = pipe; process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do {
            let recorder = CaptureRecorder(directory: captureDirectory)
            try process.run(); reader = process; connected = true
            lastReceived = nil; lastAdvance = nil; lastSample = nil; setPhase("starting")
            DispatchQueue.global(qos: .utility).async {
                defer { try? pipe.fileHandleForReading.close() }
                var pending = Data(), failure: String?
                do {
                    while true {
                        let chunk = pipe.fileHandleForReading.availableData
                        if chunk.isEmpty { break }
                        pending.append(chunk)
                        try checked(pending.count <= 256 * 1024, "Collector frame exceeds bound")
                        while let newline = pending.firstIndex(of: 10) {
                            let line = pending.prefix(upTo: newline); pending.removeSubrange(...newline)
                            let sample = try JSONDecoder().decode(Sample.self, from: line)
                            let round = try DispatchQueue.main.sync { () throws -> DamageRound? in
                                guard self.generation == token, !self.closing else { return nil }
                                self.failures = 0
                                return try self.accept(sample)
                            }
                            if let round = round { try recorder.append(round) }
                        }
                    }
                    try checked(pending.isEmpty, "Collector stopped with a truncated frame")
                } catch { failure = error.localizedDescription; if process.isRunning { process.terminate() } }
                process.waitUntilExit()
                let code = process.terminationStatus
                DispatchQueue.main.async {
                    if self.reader === process { self.reader = nil; self.connected = false }
                    if self.closing { self.finishClose(); return }
                    guard self.generation == token else { return }
                    self.history.suspendRecent(); self.retryAfter = Date().addingTimeInterval(3)
                    let emitted: Bool
                    if let failure = failure {
                        self.failures += 1; self.blockedPID = pid; emitted = self.setPhase("error", failure)
                    } else if [65, 66, 75].contains(code) {
                        self.failures += 1; self.blockedPID = pid
                        emitted = self.setPhase("error", code == 75 ? "Another collector is already running." : "The existing collector could not read this client (\(code)).")
                    } else if code == 67 {
                        // UnityFramework is not loaded yet during game launch; retry without blocking this PID.
                        emitted = self.setPhase("starting")
                    } else {
                        self.failures += 1
                        if code != 0 && self.failures >= 3 {
                            self.blockedPID = pid; emitted = self.setPhase("error", "The collector disconnected repeatedly. Resume to retry.")
                        } else { emitted = self.setPhase("starting") }
                    }
                    if !emitted { self.emit() }
                }
            }
        } catch { connected = false; setPhase("error", error.localizedDescription); retryAfter = Date().addingTimeInterval(5) }
    }

    @discardableResult func accept(_ sample: Sample) throws -> DamageRound? {
        sourceStatus = sample.status; lastReceived = clock()
        if sample.status == "live" {
            try checked(sample.isValid, "Invalid live damage frame")
            if let active = sample.battle_active {
                if active && battleWasActive != true { history.beginBattle() }
                battleWasActive = active
                if !active && sample.ended != 1 {
                    var waiting = sample; waiting.status = "waiting"
                    history.observe(waiting); sourceStatus = "waiting"
                    lastAdvance = nil; lastSample = nil
                    if !refreshHealth() { emit() }
                    return nil
                }
            }
            if lastSample?.battle_token != sample.battle_token || lastSample?.frame != sample.frame || lastSample?.game_seconds != sample.game_seconds {
                lastAdvance = clock()
            }
            lastSample = sample
            let changed = history.observe(sample)
            if !refreshHealth() { emit() }
            return changed ? history.display : nil
        }
        if sample.status == "waiting" { history.observe(sample); lastAdvance = nil; lastSample = nil; battleWasActive = false }
        else { history.suspendRecent() }
        if !refreshHealth() { emit() }
        return nil
    }

    @discardableResult func refreshHealth() -> Bool {
        guard monitoring, connected, blockedPID == nil, let received = lastReceived else { return false }
        if clock() - received > 3 { history.suspendRecent(); return setPhase("delayed") }
        else if sourceStatus == "waiting" { return setPhase("waitingBattle") }
        else if sourceStatus != "live" { return setPhase("syncing") }
        else if history.current == nil { return setPhase(history.display?.last.ended == 1 ? "ended" : "waitingDamage") }
        else if let advance = lastAdvance, clock() - advance > 3 { history.suspendRecent(); return setPhase("stalled") }
        else { return setPhase("live") }
    }

    func close() {
        guard !closing else { return }
        closing = true; timer?.invalidate(); stopReader()
        if reader == nil { finishClose(); return }
        let owned = reader
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
            if let process = owned, self.reader === process, process.isRunning {
                // This PID is the still-running Process created by this session, never the game.
                _ = Darwin.kill(process.processIdentifier, SIGKILL)
            }
        }
    }

    private func finishClose() { setPhase("stopped"); onClosed?() }
}
