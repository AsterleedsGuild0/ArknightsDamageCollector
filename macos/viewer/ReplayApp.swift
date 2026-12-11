import AppKit
import UniformTypeIdentifiers

final class ReplayApp: NSObject, NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate {
    private var window: NSWindow!
    private let status = NSTextField(wrappingLabelWithString: "打开 JSONL 记录，查看每组的最后一次观测。")
    private let totals = NSTextField(labelWithString: "等待导入记录")
    private let detail = NSTextField(wrappingLabelWithString: "平均 DPS = 累计伤害 ÷ 游戏战斗时间。记录分组不等同于游戏 HUD 回合号。")
    private let source = NSTextField(wrappingLabelWithString: "")
    private let picker = NSPopUpButton(frame: .zero, pullsDown: false)
    private let table = NSTableView()
    private var document: ReplayDocument?
    private var ids: [String] = []
    private var importOperation: Operation?
    private let queue: OperationQueue = {
        let value = OperationQueue(); value.maxConcurrentOperationCount = 1; value.qualityOfService = .userInitiated
        return value
    }()
    private var generation = UUID()
    private var pendingURL: URL?

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        let menu = NSMenu(), appItem = NSMenuItem(), appMenu = NSMenu()
        appMenu.addItem(withTitle: "退出 DPS 记录", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu; menu.addItem(appItem)
        let fileItem = NSMenuItem(), fileMenu = NSMenu(title: "文件")
        let open = fileMenu.addItem(withTitle: "打开记录…", action: #selector(openFile), keyEquivalent: "o"); open.target = self
        fileItem.submenu = fileMenu; menu.addItem(fileItem); NSApp.mainMenu = menu
        window = NSWindow(contentRect: NSRect(x: 70, y: 100, width: 1100, height: 640),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "明日方舟 DPS 记录"; window.minSize = NSSize(width: 950, height: 500)
        let root = NSStackView(); root.orientation = .vertical; root.alignment = .leading; root.spacing = 16
        root.edgeInsets = NSEdgeInsets(top: 24, left: 24, bottom: 24, right: 24)
        root.translatesAutoresizingMaskIntoConstraints = false
        window.contentView!.addSubview(root)
        NSLayoutConstraint.activate([
            root.topAnchor.constraint(equalTo: window.contentView!.topAnchor), root.bottomAnchor.constraint(equalTo: window.contentView!.bottomAnchor),
            root.leadingAnchor.constraint(equalTo: window.contentView!.leadingAnchor), root.trailingAnchor.constraint(equalTo: window.contentView!.trailingAnchor)
        ])
        let title = NSTextField(labelWithString: "伤害记录"); title.font = .systemFont(ofSize: 26, weight: .semibold)
        totals.font = .monospacedDigitSystemFont(ofSize: 20, weight: .medium)
        status.textColor = .secondaryLabelColor; detail.textColor = .secondaryLabelColor; source.textColor = .secondaryLabelColor
        root.addArrangedSubview(title); root.addArrangedSubview(status); root.addArrangedSubview(totals)
        let controls = NSStackView(); controls.orientation = .horizontal; controls.spacing = 12
        let button = NSButton(title: "打开 JSONL 记录…", target: self, action: #selector(openFile)); button.bezelStyle = .rounded
        controls.addArrangedSubview(button)
        picker.isEnabled = false; picker.target = self; picker.action = #selector(selectGroup)
        picker.widthAnchor.constraint(equalToConstant: 390).isActive = true
        controls.addArrangedSubview(picker); root.addArrangedSubview(controls)
        for (id, title, width) in [("name", "干员", 180.0), ("total", "总伤害", 140), ("dps", "平均 DPS", 125),
                                   ("physical", "物理", 130), ("arts", "法术", 130), ("true", "真实", 115), ("elemental", "元素", 115)] {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(id)); column.title = title; column.width = width
            table.addTableColumn(column)
        }
        table.dataSource = self; table.delegate = self; table.rowHeight = 38; table.usesAlternatingRowBackgroundColors = true
        let scroll = NSScrollView(); scroll.documentView = table; scroll.hasVerticalScroller = true; scroll.hasHorizontalScroller = true
        scroll.borderType = .bezelBorder; root.addArrangedSubview(scroll)
        scroll.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -48).isActive = true
        scroll.heightAnchor.constraint(greaterThanOrEqualToConstant: 220).isActive = true
        root.addArrangedSubview(detail); root.addArrangedSubview(source)
        for label in [status, detail, source] { label.widthAnchor.constraint(equalTo: root.widthAnchor, constant: -48).isActive = true }
        window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
        if let url = pendingURL { load(url); pendingURL = nil }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) { importOperation?.cancel(); queue.cancelAllOperations() }
    func application(_ application: NSApplication, open urls: [URL]) {
        guard let url = urls.first else { return }
        if window == nil { pendingURL = url } else { load(url) }
    }
    @objc private func openFile() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = false; panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [UTType(filenameExtension: "jsonl") ?? .data, .json, .plainText]
        panel.beginSheetModal(for: window) { [weak self] answer in
            if answer == .OK, let url = panel.url { self?.load(url) }
        }
    }
    private func load(_ url: URL) {
        importOperation?.cancel()
        let token = UUID(); generation = token; status.stringValue = "正在导入 \(url.lastPathComponent)…"
        let operation = BlockOperation(); importOperation = operation
        operation.addExecutionBlock { [weak self, weak operation] in
            guard let operation = operation else { return }
            let result = Result { try ReplayDocument.load(url, cancelled: { operation.isCancelled }) }
            DispatchQueue.main.async {
                guard let self = self, self.generation == token else { return }
                switch result {
                case .success(let document):
                    self.document = document
                    self.picker.removeAllItems()
                    for (index, group) in document.groups.enumerated() {
                        self.picker.addItem(withTitle: "记录组 \(index + 1) · 流 \(group.last.stream_id) · 标记 \(group.last.round_marker)")
                    }
                    self.picker.selectItem(at: document.groups.count - 1); self.picker.isEnabled = true
                    self.status.stringValue = "已导入 \(document.observations) 条观测 · \(document.groups.count) 组 · \(url.lastPathComponent)"
                    self.status.toolTip = url.path
                    self.selectGroup()
                case .failure(let error):
                    self.status.stringValue = "导入失败：\(error.localizedDescription)" + (self.document == nil ? "" : "。下方仍显示上一份记录。")
                }
            }
        }
        queue.addOperation(operation)
    }
    private var group: ReplayGroup? {
        guard let document = document, document.groups.indices.contains(picker.indexOfSelectedItem) else { return nil }
        return document.groups[picker.indexOfSelectedItem]
    }
    @objc private func selectGroup() {
        guard let group = group else { return }
        let entry = group.last
        ids = entry.operators.keys.sorted {
            let a = entry.operators[$0]!.total, b = entry.operators[$1]!.total
            return a == b ? $0 < $1 : a > b
        }
        totals.stringValue = "总伤害 \(number(entry.total))    平均 DPS \(number(entry.averageDPS))    战斗 \(String(format: "%.2f", entry.game_seconds)) 秒"
        let observation = entry.counters_carried_forward ? "结束帧沿用之前的计数" : entry.ended ? "最后记录带有结束标记" : "最后观测，未记录结束标记"
        detail.stringValue = "\(observation) · \(group.observations) 条观测 · 平均 DPS 按游戏战斗时间计算，不累加快照。"
        source.stringValue = "来源 \(entry.source_layout) · 第 \(entry.frame) 帧 · 采集 \(entry.capture_id)"
        table.reloadData()
    }
    private func number(_ value: Double?) -> String { value.map { String(format: "%.2f", $0) } ?? "—" }
    func numberOfRows(in tableView: NSTableView) -> Int { ids.count }
    func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        guard ids.indices.contains(row), let group = group, let damage = group.last.operators[ids[row]] else { return nil }
        let id = column?.identifier.rawValue ?? "", text: String
        switch id {
        case "name": text = operatorName(ids[row])
        case "total": text = number(damage.total)
        case "dps": text = number(group.last.game_seconds > 0 ? damage.total / group.last.game_seconds : nil)
        case "physical": text = number(damage.physical)
        case "arts": text = number(damage.arts)
        case "true": text = number(damage.true_damage)
        default: text = number(damage.elemental)
        }
        let field = NSTextField(labelWithString: text)
        field.font = id == "name" ? .systemFont(ofSize: 13, weight: .medium) : .monospacedDigitSystemFont(ofSize: 13, weight: .regular)
        field.lineBreakMode = .byTruncatingTail; field.toolTip = ids[row]
        return field
    }
}
