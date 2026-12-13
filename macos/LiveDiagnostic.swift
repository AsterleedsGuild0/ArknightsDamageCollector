import Foundation

enum LiveDiagnostic: String, Codable, LocalizedError {
    case missingClient, clientPath, clientIdentifier, clientVersion, clientChanged, collectorChanged, signature
    case multipleClients, clientExited, clientInvalid, readUnavailable, lockAccess, collectorBusy
    case appBusy, appLockAccess, invalidDefaults
    case disconnected, frameSize, truncated, invalidFrame

    func message(chinese: Bool) -> String {
        switch self {
        case .invalidDefaults: return chinese ? "悬浮窗默认配置无效。" : "Invalid overlay defaults."
        case .appBusy: return chinese ? "另一个统计程序正在运行，请先关闭后再试。" : "Another statistics app is running. Close it and try again."
        case .appLockAccess: return chinese ? "无法访问统计程序的锁文件。" : "Cannot access the statistics app lock."
        case .missingClient: return chinese ? "未找到已验证的游戏副本。此版本不会创建或修改客户端。" : "The verified game copy is missing. This version cannot create or modify it."
        case .clientPath: return chinese ? "游戏路径与已验证的副本不一致。" : "The game path does not match the verified copy."
        case .clientIdentifier: return chinese ? "游戏副本标识不匹配。" : "The identifier of the game copy does not match."
        case .clientVersion: return chinese ? "游戏副本版本已变化，需要重新验证兼容性。" : "The game version changed. Compatibility needs verification."
        case .clientChanged: return chinese ? "游戏副本已变化，已停止启动。" : "The game copy changed. Launch stopped."
        case .collectorChanged: return chinese ? "采集器文件校验失败。" : "Collector file verification failed."
        case .signature: return chinese ? "组件签名校验失败。未修改任何客户端文件。" : "Signature verification failed. No client files were modified."
        case .multipleClients: return chinese ? "有多个游戏副本正在运行。" : "Multiple game copies are running."
        case .clientExited: return chinese ? "游戏副本已退出。" : "The game copy exited."
        case .clientInvalid: return chinese ? "运行中的游戏副本校验失败。" : "The running game copy failed validation."
        case .readUnavailable: return chinese ? "此客户端无法使用只读采集。" : "Read-only collection is unavailable for this client."
        case .lockAccess: return chinese ? "无法访问采集器锁文件。" : "Cannot access the collector lock file."
        case .collectorBusy: return chinese ? "已有另一个采集器正在运行。" : "Another collector is already running."
        case .disconnected: return chinese ? "采集器多次断开连接。点击继续可重试。" : "The collector disconnected repeatedly. Resume to retry."
        case .frameSize: return chinese ? "采集器数据帧过大。" : "The collector frame is too large."
        case .truncated: return chinese ? "采集器停止时数据帧不完整。" : "The collector stopped with an incomplete frame."
        case .invalidFrame: return chinese ? "战斗数据帧无效。" : "Invalid battle data frame."
        }
    }

    static func consoleMessage(_ error: Error) -> String {
        (error as? LiveDiagnostic)?.message(chinese: false) ?? error.localizedDescription
    }

    var errorDescription: String? {
        message(chinese: Locale.preferredLanguages.first?.hasPrefix("zh") == true)
    }

    static func readerExit(_ code: Int32) -> LiveDiagnostic? {
        switch code {
        case 65: return .clientInvalid
        case 66: return .readUnavailable
        case 74: return .lockAccess
        case 75: return .collectorBusy
        default: return nil
        }
    }
}

func checked(_ condition: Bool, _ diagnostic: LiveDiagnostic) throws {
    if !condition { throw diagnostic }
}
