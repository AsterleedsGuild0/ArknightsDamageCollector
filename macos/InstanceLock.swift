import Foundation
import Darwin

final class InstanceLock {
    private let descriptor: Int32
    init(path: URL) throws {
        do {
            try FileManager.default.createDirectory(at: path.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
        } catch { throw LiveDiagnostic.appLockAccess }
        let fd = open(path.path, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0o600)
        try checked(fd >= 0, .appLockAccess)
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            let failure: LiveDiagnostic = errno == EWOULDBLOCK ? .appBusy : .appLockAccess
            close(fd)
            throw failure
        }
        descriptor = fd
    }
    deinit { close(descriptor) }
}
