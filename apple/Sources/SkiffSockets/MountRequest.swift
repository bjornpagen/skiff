import Darwin

/// Request publication in the existing shared folder. Only the mounting app
/// can create this file. Its contents never identify a host or carry a key.
public enum MountRequest {
    @discardableResult
    public static func send(in folder: String) -> Bool {
        let dir = open(folder, O_DIRECTORY | O_RDONLY | O_CLOEXEC | O_NOFOLLOW)
        guard dir >= 0 else { return false }
        defer { close(dir) }
        var info = stat()
        guard fstat(dir, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else { return false }
        let fd = openat(dir, "desktop.request", O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return false }
        defer { close(fd) }
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
            info.st_uid == geteuid(), info.st_mode & 0o077 == 0, info.st_nlink == 1
        else { return false }
        var pulse: UInt8 = 1
        return pwrite(fd, &pulse, 1, 0) == 1
    }
}

extension Connection {
    /// A missing pair, a missing folder or a stale socket can need the provider.
    /// Never reclaim a displaced desktop or retry a protocol refusal.
    public var needsMount: Bool {
        switch self {
        case .stuck(.nothing), .stuck(.unreadable), .waiting(_, _, .silent): true
        default: false
        }
    }
}
