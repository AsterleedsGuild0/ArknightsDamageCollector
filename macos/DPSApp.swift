import AppKit
import Foundation
import Darwin

final class DPSApp: NSObject, NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate {
    var window: NSWindow!
    let status = NSTextField(labelWithString: "准备就绪")
    let totals = NSTextField(labelWithString: "等待战斗数据")
    let detail = NSTextField(labelWithString: "支持卫戍协议 · 平均 DPS 按游戏内战斗时间计算")
    let table = NSTableView()
    let startButton = NSButton(title: "启动游戏", target: nil, action: nil)
    let pauseButton = NSButton(title: "暂停采集", target: nil, action: nil)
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
        actions.addItem(withTitle: "退出 DPS 统计", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        application.submenu = actions; menu.addItem(application); NSApp.mainMenu = menu
        window = NSWindow(contentRect: NSRect(x: 70, y: 100, width: 1060, height: 600), styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "明日方舟 DPS"; window.minSize = NSSize(width: 860, height: 420)
        let root = NSStackView(); root.orientation = .vertical; root.alignment = .leading; root.spacing = 16
        root.edgeInsets = NSEdgeInsets(top: 24, left: 24, bottom: 20, right: 24)
        root.translatesAutoresizingMaskIntoConstraints = false
        window.contentView!.addSubview(root)
        NSLayoutConstraint.activate([root.topAnchor.constraint(equalTo: window.contentView!.topAnchor), root.bottomAnchor.constraint(equalTo: window.contentView!.bottomAnchor), root.leadingAnchor.constraint(equalTo: window.contentView!.leadingAnchor), root.trailingAnchor.constraint(equalTo: window.contentView!.trailingAnchor)])
        let title = NSTextField(labelWithString: "战斗伤害统计"); title.font = .systemFont(ofSize: 26, weight: .semibold)
        status.font = .systemFont(ofSize: 14, weight: .medium); status.textColor = .secondaryLabelColor
        totals.font = .monospacedDigitSystemFont(ofSize: 20, weight: .medium)
        detail.textColor = .secondaryLabelColor
        root.addArrangedSubview(title); root.addArrangedSubview(status); root.addArrangedSubview(totals)
        let controls = NSStackView(); controls.orientation = .horizontal; controls.spacing = 12
        startButton.target = self; startButton.action = #selector(start)
        pauseButton.target = self; pauseButton.action = #selector(toggleMonitoring)
        for button in [startButton, pauseButton] { button.bezelStyle = .rounded; controls.addArrangedSubview(button) }
        let files = NSButton(title: "打开记录", target: self, action: #selector(openRecords)); files.bezelStyle = .rounded
        controls.addArrangedSubview(files); root.addArrangedSubview(controls)
        table.columnAutoresizingStyle = .noColumnAutoresizing
        let columns: [(String, String, CGFloat)] = [("name", "干员", 150), ("total", "总伤害", 110), ("dps", "平均 DPS", 100), ("recent", "近 5 秒 DPS", 115), ("physical", "物理", 100), ("arts", "法术", 100), ("true", "真实", 90), ("elemental", "元素", 90)]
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
            preparing = true; startButton.isEnabled = false; status.stringValue = "校验现有副本和采集器…"
            let resources = Bundle.main.resourceURL!
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let verified = try ExistingRuntime.validate(resources: resources)
                    DispatchQueue.main.async {
                        self.runtime = verified; self.preparing = false; self.startButton.isEnabled = true; self.start()
                    }
                } catch {
                    DispatchQueue.main.async {
                        self.preparing = false; self.startButton.isEnabled = true; self.status.stringValue = error.localizedDescription
                    }
                }
            }
            return
        }
        let existing = NSRunningApplication.runningApplications(withBundleIdentifier: clientIdentifier)
        if existing.count == 1, let url = existing[0].bundleURL {
            guard runtime.matches(url) else { status.stringValue = "运行中的客户端路径不匹配，已停止连接。"; return }
            gameURL = url; existing[0].activate(options: [.activateAllWindows]); showExistingGame(); return
        }
        if existing.count > 1 { status.stringValue = "检测到多个隔离客户端，请保留一个。"; return }
        blockedPID = nil; failures = 0
        launchError = nil
        launch(runtime.gameURL)
    }
    private func showExistingGame() {
        startButton.title = "显示游戏"
        // Activating a window must not resume collection or reset its failure state.
        if !monitoring { status.stringValue = "已暂停采集" }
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
                    let reasons: [Int32: String] = [64: "客户端标识不匹配", 65: "Unity 加载失败", 66: "Unity 入口不兼容",
                        67: "Unity 入口不兼容", 68: "共享资源读取或只读保护校验失败", 69: "原游戏数据校验失败", 75: "已有隔离客户端正在启动"]
                    let reason = reasons[completed.terminationStatus] ?? "客户端异常退出（\(completed.terminationStatus)）"
                    self.launchError = reason; self.status.stringValue = reason
                }
            }
        }
        do {
            try process.run(); gameProcess = process; status.stringValue = "游戏启动中…"; startButton.title = "显示游戏"
            DispatchQueue.main.asyncAfter(deadline: .now()+2) { NSRunningApplication(processIdentifier: process.processIdentifier)?.activate(options: [.activateAllWindows]) }
        } catch { status.stringValue = "启动失败：\(error.localizedDescription)" }
    }
    @objc func toggleMonitoring() {
        monitoring.toggle(); pauseButton.title = monitoring ? "暂停采集" : "继续采集"
        if monitoring { blockedPID = nil; failures = 0; retryAfter = .distantPast; pollGame() }
        else { stopReader(); history.suspendRecent(); status.stringValue = "已暂停采集"; redraw() }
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
                status.stringValue = "检测到多个隔离客户端，已暂停连接。"
            }
            else if gameProcess?.isRunning != true {
                stopReader()
                startButton.title = "启动游戏"
                status.stringValue = launchError ?? "等待隔离客户端启动"; history.disconnect(); redraw(); activePID = nil; blockedPID = nil
            }
            return
        }
        let pid = apps[0].processIdentifier
        guard runtime.matches(url) else {
            stopReader(); status.stringValue = "运行中的客户端路径不匹配，已停止连接。"; return
        }
        if reader != nil {
            if activePID != pid { stopReader(); history.disconnect(); redraw() }
            return
        }
        guard Date() >= retryAfter else { return }
        guard blockedPID != pid else { return }
        gameURL = url
        if activePID != pid { history.disconnect(); activePID = pid; failures = 0 }
        startReader(pid: pid, app: url)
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
            status.stringValue = "正在连接战斗数据…"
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
                    failure = error.localizedDescription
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
                        self.blockedPID = pid; self.status.stringValue = "采集已停止：\(failure)"
                    } else if let diagnostic = LiveDiagnostic.readerExit(code) {
                        self.blockedPID = pid
                        self.status.stringValue = diagnostic.message(chinese: true)
                    } else if code == 67 {
                        self.status.stringValue = "游戏启动中；若出现系统资源访问提示，请完成确认。"
                    } else if code != 0 && self.failures >= 3 {
                        self.blockedPID = pid; self.status.stringValue = "采集连接异常；暂停后继续可重试"
                    } else {
                        self.status.stringValue = "采集器已断开，稍后重新连接…"
                    }
                }
            }
        } catch { status.stringValue = error.localizedDescription; retryAfter = Date().addingTimeInterval(5) }
    }
    @discardableResult func accept(_ sample: Sample) throws -> DamageRound? {
        let now = ProcessInfo.processInfo.systemUptime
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
        if sample.status == "waiting" { history.observe(sample); lastSample = nil; lastAdvance = nil }
        else { history.suspendRecent() }
        refreshHealth(); redraw(); return nil
    }
    func refreshHealth() {
        guard monitoring, reader?.isRunning == true, blockedPID == nil, let received = lastReceived else { return }
        let now = ProcessInfo.processInfo.systemUptime
        if now - received > 3 {
            status.stringValue = "数据已延迟 · 保留最后读数"; history.suspendRecent(); table.reloadData()
        } else if sourceStatus == "waiting" {
            status.stringValue = "等待卫戍协议战斗 · 每 0.5 秒采集"
        } else if sourceStatus != "live" {
            status.stringValue = "同步战斗数据 · 保留最后读数"
        } else if history.current == nil {
            status.stringValue = history.display?.last.ended == 1 ? "本回合已结束 · 等待下一回合" : "等待有效伤害 · 保留最后读数"
        } else if let advance = lastAdvance, now - advance > 3 {
            status.stringValue = "采集连接正常 · 游戏战斗计时未推进"
        } else { status.stringValue = "实时采集中 · 每 0.5 秒采集" }
    }
    func redraw() {
        let snapshot = history.display?.last
        guard snapshot != nil else {
            totals.stringValue = "等待战斗数据"; sortedIDs = []; table.reloadData(); return
        }
        sortedIDs = (snapshot?.operators ?? [:]).keys.sorted {
            let a = snapshot!.operators![$0]!.total, b = snapshot!.operators![$1]!.total
            return a == b ? $0 < $1 : a > b
        }
        let total = snapshot?.operators?.values.reduce(0) { $0+$1.total } ?? 0
        let seconds = snapshot?.game_seconds ?? 0
        let round = history.display!
        let state = round.last.ended == 1 ? (round.countersCarriedForward ? "结束时最后读数" : "已结束") : (history.current == nil ? "上次观测" : "本回合")
        let label = "第 \(round.number) 组 · \(state)"
        totals.stringValue = "\(label)  总伤害 \(number(total))    平均 DPS \(number(seconds > 0 ? total/seconds : 0))    战斗 \(String(format: "%.1f", seconds)) 秒"
        detail.stringValue = "卫戍协议 · 平均 DPS = 累计伤害 ÷ 游戏战斗时间 · 重复干员按角色合计 · 回合切换保留最后读数"
        table.reloadData()
    }
    func number(_ value: Double) -> String { String(format: "%.2f", value) }
    func numberOfRows(in tableView: NSTableView) -> Int { sortedIDs.count }
    func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        guard row < sortedIDs.count, let id = column?.identifier.rawValue,
              let damage = history.display?.last.operators?[sortedIDs[row]] else { return nil }
        let key = sortedIDs[row], text: String
        switch id {
        case "name": text = operatorName(key)
        case "total": text = number(damage.total)
        case "dps": text = number(history.averageDPS(for: key))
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
