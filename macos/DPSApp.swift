import AppKit
import Foundation
import Darwin

final class DPSApp: NSObject, NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate {
    let chinese: Bool

    init(chinese: Bool = prefersSimplifiedChinese()) {
        self.chinese = chinese
        super.init()
    }

    private func label(_ zh: String, _ en: String) -> String { chinese ? zh : en }

    private func message(_ error: Error) -> String {
        if let diagnostic = error as? LiveDiagnostic { return diagnostic.message(chinese: chinese) }
        if error is DecodingError { return LiveDiagnostic.invalidFrame.message(chinese: chinese) }
        return error.localizedDescription
    }

    var window: NSWindow!
    private(set) lazy var status = NSTextField(labelWithString: self.label("准备就绪", "Ready"))
    private(set) lazy var totals = NSTextField(labelWithString: self.label("等待战斗数据", "Waiting for battle data"))
    private(set) lazy var detail = NSTextField(labelWithString: self.label("支持卫戍协议 · 平均 DPS 按游戏内战斗时间计算", "Garrison Protocol · Average DPS uses in-game battle time"))
    let table = NSTableView()
    private(set) lazy var startButton = NSButton(title: self.label("启动游戏", "Launch game"), target: nil, action: nil)
    private(set) lazy var pauseButton = NSButton(title: self.label("暂停采集", "Pause"), target: nil, action: nil)
    let history = DamageHistory()
    var sortedIDs: [String] = []
    var gameURL: URL?
    var gameProcess: Process?
    var reader: Process?
    var generation = UUID()
    var timer: Timer?
    var preparing = false
    var monitoring = true
    var activePID: pid_t?
    var lastFile: URL?
    var retryAfter = Date.distantPast
    var failures = 0
    var blockedPID: pid_t?
    var launchError: String?
    var runtime: ExistingRuntime?
    var lastReceived: TimeInterval?
    var lastAdvance: TimeInterval?
    var lastSample: Sample?
    var sourceStatus = "waiting"

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        let menu = NSMenu(), application = NSMenuItem(), actions = NSMenu()
        actions.addItem(withTitle: self.label("退出 DPS 统计", "Quit Arknights DPS"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        application.submenu = actions; menu.addItem(application); NSApp.mainMenu = menu
        window = NSWindow(contentRect: NSRect(x: 70, y: 100, width: 1060, height: 600), styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = self.label("明日方舟 DPS", "Arknights DPS"); window.minSize = NSSize(width: 860, height: 420)
        let root = NSStackView(); root.orientation = .vertical; root.alignment = .leading; root.spacing = 16
        root.edgeInsets = NSEdgeInsets(top: 24, left: 24, bottom: 20, right: 24)
        root.translatesAutoresizingMaskIntoConstraints = false
        window.contentView!.addSubview(root)
        NSLayoutConstraint.activate([root.topAnchor.constraint(equalTo: window.contentView!.topAnchor), root.bottomAnchor.constraint(equalTo: window.contentView!.bottomAnchor), root.leadingAnchor.constraint(equalTo: window.contentView!.leadingAnchor), root.trailingAnchor.constraint(equalTo: window.contentView!.trailingAnchor)])
        let title = NSTextField(labelWithString: self.label("战斗伤害统计", "Battle damage")); title.font = .systemFont(ofSize: 26, weight: .semibold)
        status.font = .systemFont(ofSize: 14, weight: .medium); status.textColor = .secondaryLabelColor
        totals.font = .monospacedDigitSystemFont(ofSize: 20, weight: .medium)
        detail.textColor = .secondaryLabelColor
        root.addArrangedSubview(title); root.addArrangedSubview(status); root.addArrangedSubview(totals)
        let controls = NSStackView(); controls.orientation = .horizontal; controls.spacing = 12
        startButton.target = self; startButton.action = #selector(start)
        pauseButton.target = self; pauseButton.action = #selector(toggleMonitoring)
        for button in [startButton, pauseButton] { button.bezelStyle = .rounded; controls.addArrangedSubview(button) }
        let files = NSButton(title: self.label("打开记录", "Open recordings"), target: self, action: #selector(openRecords)); files.bezelStyle = .rounded
        controls.addArrangedSubview(files); root.addArrangedSubview(controls)
        table.columnAutoresizingStyle = .noColumnAutoresizing
        let columns: [(String, String, CGFloat)] = [
            ("name", self.label("干员", "Operator"), 150),
            ("total", self.label("总伤害", "Damage"), 110),
            ("dps", self.label("平均 DPS", "Avg. DPS"), 100),
            ("recent", self.label("近 5 秒 DPS", "5s DPS"), 115),
            ("physical", self.label("物理", "Physical"), 100),
            ("arts", self.label("法术", "Arts"), 100),
            ("true", self.label("真实", "True"), 90),
            ("elemental", self.label("元素", "Elemental"), 90)]
        for (id, title, width) in columns {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(id)); column.title = title; column.width = width
            table.addTableColumn(column)
        }
        table.dataSource = self; table.delegate = self; table.rowHeight = 38
        table.usesAlternatingRowBackgroundColors = true
        let scroll = NSScrollView(); scroll.documentView = table; scroll.hasVerticalScroller = true; scroll.hasHorizontalScroller = true
        scroll.borderType = .bezelBorder; root.addArrangedSubview(scroll)
        NSLayoutConstraint.activate([scroll.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -48), scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 180)])
        root.addArrangedSubview(detail)
        window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            self?.pollGame(); self?.refreshHealth()
        }
        if !CommandLine.arguments.contains("--no-autostart") { start() }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) { timer?.invalidate(); stopReader() }

    @objc func start() {
        guard !preparing else { return }
        if let process = gameProcess, process.isRunning {
            NSRunningApplication(processIdentifier: process.processIdentifier)?.activate(options: [.activateAllWindows])
            showExistingGame(); return
        }
        guard let runtime = runtime else {
            preparing = true; startButton.isEnabled = false; status.stringValue = self.label("校验现有副本和采集器…", "Verifying the existing game copy and collector…")
            let resources = Bundle.main.resourceURL!
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let verified = try ExistingRuntime.validate(resources: resources)
                    DispatchQueue.main.async {
                        self.runtime = verified; self.preparing = false; self.startButton.isEnabled = true; self.start()
                    }
                } catch {
                    DispatchQueue.main.async {
                        self.preparing = false; self.startButton.isEnabled = true; self.status.stringValue = self.message(error)
                    }
                }
            }
            return
        }
        let existing = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        if existing.count == 1, let url = existing[0].bundleURL {
            guard runtime.matches(url) else { status.stringValue = self.label("运行中的客户端路径不匹配，已停止连接。", "Unexpected game path. Collection stopped."); return }
            gameURL = url; existing[0].activate(options: [.activateAllWindows]); showExistingGame(); return
        }
        if existing.count > 1 { status.stringValue = self.label("检测到多个隔离客户端，请保留一个。", "Multiple game copies are running. Keep one open."); return }
        blockedPID = nil; failures = 0
        launchError = nil
        launch(runtime.gameURL)
    }
    private func showExistingGame() {
        startButton.title = self.label("显示游戏", "Show game")
        // Activating a window must not resume collection or reset its failure state.
        if !monitoring { status.stringValue = self.label("已暂停采集", "Collection paused") }
    }
    func launch(_ url: URL) {
        gameURL = url
        let process = Process(); process.executableURL = url.appendingPathComponent("Arknights")
        process.standardInput = FileHandle.nullDevice; process.standardOutput = FileHandle.nullDevice; process.standardError = FileHandle.nullDevice
        var environment = ProcessInfo.processInfo.environment
        environment["MTL_HUD_ENABLED"] = "0"
        environment["MTL_HUD_LOG_ENABLED"] = "0"
        process.environment = environment
        process.terminationHandler = { [weak self] completed in
            DispatchQueue.main.async {
                guard let self = self, self.gameProcess === completed else { return }
                self.gameProcess = nil
                if completed.terminationStatus != 0 {
                    let reasons: [Int32: String] = [
                        64: self.label("客户端标识不匹配", "Unexpected client identifier"),
                        65: self.label("Unity 加载失败", "Unity failed to load"),
                        66: self.label("Unity 入口不兼容", "Incompatible Unity entry point"),
                        67: self.label("Unity 入口不兼容", "Incompatible Unity entry point"),
                        68: self.label("共享资源读取或只读保护校验失败", "Could not read shared resources or verify read-only protection"),
                        69: self.label("原游戏数据校验失败", "Game data verification failed"),
                        75: self.label("已有隔离客户端正在启动", "A game copy is already starting"),
                    ]
                    let reason = reasons[completed.terminationStatus] ?? self.label("客户端异常退出（\(completed.terminationStatus)）", "Game exited with code \(completed.terminationStatus)")
                    self.launchError = reason; self.status.stringValue = reason
                }
            }
        }
        do {
            try process.run(); gameProcess = process; status.stringValue = self.label("游戏启动中…", "Launching game…"); startButton.title = self.label("显示游戏", "Show game")
            DispatchQueue.main.asyncAfter(deadline: .now()+2) { NSRunningApplication(processIdentifier: process.processIdentifier)?.activate(options: [.activateAllWindows]) }
        } catch { status.stringValue = self.label("启动失败：\(error.localizedDescription)", "Game launch failed. \(error.localizedDescription)") }
    }
    @objc func toggleMonitoring() {
        monitoring.toggle(); pauseButton.title = monitoring ? self.label("暂停采集", "Pause") : self.label("继续采集", "Resume")
        if monitoring { blockedPID = nil; failures = 0; retryAfter = .distantPast; pollGame() }
        else { stopReader(); history.suspendRecent(); status.stringValue = self.label("已暂停采集", "Collection paused"); redraw() }
    }
    @objc func openRecords() {
        let folder = supportRoot.appendingPathComponent("Captures")
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(folder)
    }
    func pollGame() {
        guard monitoring, !preparing, let runtime = runtime else { return }
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        guard apps.count == 1, let url = apps[0].bundleURL else {
            if apps.count > 1 {
                stopReader(); history.disconnect(); redraw()
                status.stringValue = self.label("检测到多个隔离客户端，已暂停连接。", "Multiple game copies detected. Connection paused.")
            }
            else if gameProcess?.isRunning != true {
                stopReader()
                startButton.title = self.label("启动游戏", "Launch game")
                status.stringValue = launchError ?? self.label("等待隔离客户端启动", "Waiting for the game copy to launch"); history.disconnect(); redraw(); activePID = nil; blockedPID = nil
            }
            return
        }
        let pid = apps[0].processIdentifier
        guard runtime.matches(url) else {
            stopReader(); status.stringValue = self.label("运行中的客户端路径不匹配，已停止连接。", "Unexpected game path. Collection stopped."); return
        }
        if reader != nil {
            if activePID != pid { stopReader(); history.disconnect(); redraw() }
            return
        }
        guard Date() >= retryAfter else { return }
        guard blockedPID != pid else { return }
        gameURL = url
        selectClient(pid)
        startReader(pid: pid, app: url)
    }
    func selectClient(_ pid: pid_t) {
        guard activePID != pid else { return }
        history.disconnect(); activePID = pid; blockedPID = nil; failures = 0
    }
    func stopReader() {
        generation = UUID()
        if let process = reader, process.isRunning { process.terminate() }
    }
    func startReader(pid: pid_t, app: URL) {
        guard let runtime = runtime, runtime.matches(app) else { return }
        let process = Process(), pipe = Pipe(), token = UUID(); generation = token
        process.executableURL = runtime.collectorURL
        process.arguments = [String(pid), app.path, "0", "500"]
        process.standardOutput = pipe; process.standardError = FileHandle.nullDevice; process.standardInput = FileHandle.nullDevice
        let captures = supportRoot.appendingPathComponent("Captures")
        do {
            let recorder = CaptureRecorder(directory: captures)
            try process.run()
            reader = process; lastReceived = nil; lastAdvance = nil; lastSample = nil
            status.stringValue = self.label("正在连接战斗数据…", "Connecting to battle data…")
            DispatchQueue.global(qos: .utility).async {
                defer { try? pipe.fileHandleForReading.close() }
                var pending = Data()
                var failure: String?
                do {
                    while true {
                        let chunk = pipe.fileHandleForReading.availableData
                        if chunk.isEmpty { break }
                        pending.append(chunk)
                        try checked(pending.count <= 256*1024, .frameSize)
                        while let newline = pending.firstIndex(of: 10) {
                            let line = pending.prefix(upTo: newline); pending.removeSubrange(...newline)
                            let sample = try JSONDecoder().decode(Sample.self, from: line)
                            let round = try DispatchQueue.main.sync { () throws -> DamageRound? in
                                guard self.generation == token else { return nil }
                                self.failures = 0
                                return try self.accept(sample)
                            }
                            // Keep disk writes off the UI thread. The pipe loop is bounded
                            // and does not enqueue an unbounded backlog of render tasks.
                            if let round = round {
                                try recorder.append(round)
                                DispatchQueue.main.async {
                                    if self.generation == token { self.lastFile = recorder.url }
                                }
                            }
                        }
                    }
                    try checked(pending.isEmpty, .truncated)
                } catch {
                    failure = self.message(error)
                    if process.isRunning { process.terminate() }
                }
                process.waitUntilExit()
                let code = process.terminationStatus
                DispatchQueue.main.async {
                    if self.reader === process { self.reader = nil }
                    guard self.generation == token else { return }
                    self.history.suspendRecent(); self.redraw()
                    self.failures += 1; self.retryAfter = Date().addingTimeInterval(3)
                    if let failure = failure {
                        self.blockedPID = pid; self.status.stringValue = self.label("采集已停止：\(failure)", "Collection stopped. \(failure)")
                    } else if let diagnostic = LiveDiagnostic.readerExit(code) {
                        self.blockedPID = pid
                        self.status.stringValue = diagnostic.message(chinese: self.chinese)
                    } else if code == 67 {
                        self.status.stringValue = self.label("游戏启动中；若出现系统资源访问提示，请完成确认。", "Game starting. Respond to any system resource access prompts.")
                    } else if code != 0 && self.failures >= 3 {
                        self.blockedPID = pid; self.status.stringValue = self.label("采集连接异常；暂停后继续可重试", "Connection failed. Pause and resume to retry.")
                    } else {
                        self.status.stringValue = self.label("采集器已断开，稍后重新连接…", "Collector disconnected. Reconnecting soon…")
                    }
                }
            }
        } catch { status.stringValue = self.message(error); retryAfter = Date().addingTimeInterval(5) }
    }
    @discardableResult func accept(_ sample: Sample) throws -> DamageRound? {
        let now = ProcessInfo.processInfo.systemUptime
        if let received = lastReceived, now - received > 3 { history.suspendRecent() }
        sourceStatus = sample.status; lastReceived = now
        if sample.status == "live" {
            try checked(sample.isValid, .invalidFrame)
            let changed = history.observe(sample)
            if history.waitingForBattle {
                sourceStatus = "waiting"; lastSample = nil; lastAdvance = nil
                refreshHealth(); redraw()
                return nil
            }
            if lastSample?.battle_token != sample.battle_token || lastSample?.frame != sample.frame || lastSample?.game_seconds != sample.game_seconds {
                lastAdvance = now
            }
            lastSample = sample
            refreshHealth(); redraw()
            return changed ? history.display : nil
        }
        if sample.status == "waiting" {
            history.observe(sample); lastSample = nil; lastAdvance = nil
            if sample.reason == "no_character_stats" && history.current != nil { sourceStatus = "syncing" }
        } else { history.suspendRecent() }
        refreshHealth(); redraw(); return nil
    }
    func refreshHealth() {
        guard monitoring, reader?.isRunning == true, blockedPID == nil, let received = lastReceived else { return }
        let now = ProcessInfo.processInfo.systemUptime
        if now - received > 3 {
            status.stringValue = self.label("数据已延迟 · 保留最后读数", "Data delayed · Showing the last reading"); history.suspendRecent(); table.reloadData()
        } else if sourceStatus == "waiting" {
            status.stringValue = self.label("等待卫戍协议战斗 · 每 0.5 秒采集", "Waiting for a Garrison Protocol battle · Every 0.5 s")
        } else if sourceStatus != "live" {
            status.stringValue = self.label("同步战斗数据 · 保留最后读数", "Syncing battle data · Showing the last reading")
        } else if history.current == nil {
            status.stringValue = history.display?.last.ended == 1
                ? self.label("本回合已结束 · 等待下一回合", "Round ended · Waiting for the next round")
                : self.label("等待有效伤害 · 保留最后读数", "Waiting for damage · Showing the last reading")
        } else if let advance = lastAdvance, now - advance > 3 {
            history.suspendRecent()
            table.reloadData()
            status.stringValue = self.label("采集连接正常 · 游戏战斗计时未推进", "Connected · Battle clock stopped")
        } else { status.stringValue = self.label("实时采集中 · 每 0.5 秒采集", "Live · Every 0.5 s") }
    }
    func redraw() {
        guard let round = history.display, let operators = round.last.operators,
              let seconds = round.last.game_seconds else {
            totals.stringValue = self.label("等待战斗数据", "Waiting for battle data"); sortedIDs = []; table.reloadData(); return
        }
        sortedIDs = operators.sorted {
            let a = $0.value.total, b = $1.value.total
            return a == b ? $0.key < $1.key : a > b
        }.map(\.key)
        let total = operators.values.reduce(0) { $0 + $1.total }
        let state: String
        if round.last.ended == 1 {
            state = round.countersCarriedForward
                ? self.label("结束时最后读数", "Last reading at settlement")
                : self.label("已结束", "Ended")
        } else {
            state = history.current == nil
                ? self.label("上次观测", "Last observed")
                : self.label("本回合", "Current round")
        }
        let label = self.label("归属未验证 · 第 \(round.number) 组 · \(state)", "Attribution unknown · Group \(round.number) · \(state)")
        let duration = String(format: "%.1f", seconds)
        let damage = number(total)
        let average = round.average(total).map(number) ?? "—"
        totals.stringValue = self.label("\(label)  总伤害 \(damage)    平均 DPS \(average)    战斗 \(duration) 秒",
                                        "\(label)  Damage \(damage)    Avg. DPS \(average)    Time \(duration) s")
        detail.stringValue = self.label(
            "卫戍协议 · 平均 DPS = 累计伤害 ÷ 游戏战斗时间 · 重复干员按角色合计 · 回合切换保留最后读数",
            "Garrison Protocol · DPS uses battle time · Duplicate operators are grouped · Last reading retained between rounds")
        table.reloadData()
    }
    func number(_ value: Double) -> String { String(format: "%.2f", value) }
    func numberOfRows(in tableView: NSTableView) -> Int { sortedIDs.count }
    func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        guard row < sortedIDs.count, let id = column?.identifier.rawValue,
              let damage = history.display?.last.operators?[sortedIDs[row]] else { return nil }
        let key = sortedIDs[row], text: String
        switch id {
        case "name": text = chinese ? operatorName(key) : operatorCodename(key)
        case "total": text = number(damage.total)
        case "dps": text = history.averageDPS(for: key).map(number) ?? "—"
        case "recent": text = monitoring && reader?.isRunning == true && sourceStatus == "live" ? history.recentDPS(for: key).map(number) ?? "—" : "—"
        case "physical": text = number(damage.physical)
        case "arts": text = number(damage.arts)
        case "true": text = number(damage.true_damage)
        default: text = number(damage.elemental)
        }
        let identifier = NSUserInterfaceItemIdentifier(id)
        let field = tableView.makeView(withIdentifier: identifier, owner: self) as? NSTextField ?? NSTextField(labelWithString: "")
        field.identifier = identifier; field.stringValue = text
        field.font = id == "name" ? .systemFont(ofSize: 13, weight: .medium) : .monospacedDigitSystemFont(ofSize: 13, weight: .regular)
        field.lineBreakMode = .byTruncatingTail; field.toolTip = key
        return field
    }
}
