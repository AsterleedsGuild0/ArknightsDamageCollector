import Foundation
import Darwin

final class InstanceLock {
    private let descriptor: Int32
    init(path: URL) throws {
        try FileManager.default.createDirectory(at: path.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                 attributes: [.posixPermissions: 0o700])
        let fd = open(path.path, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0o600)
        try checked(fd >= 0, "Cannot open application lock")
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd); throw DPSFailure.message("Another DPS instance is performing this operation.")
        }
        descriptor = fd
    }
    deinit { close(descriptor) }
}
