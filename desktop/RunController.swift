import Foundation

@MainActor final class RunController {
    private let defaults: UserDefaults
    private let recentKey = "LibraryAtlas.recentReviewedPilot"
    private let activeKey = "LibraryAtlas.activeReviewedPilot"
    var cancelled = false

    init(defaults: UserDefaults) { self.defaults = defaults }

    var recentWorkspace: String? { defaults.string(forKey: recentKey) }
    var activeWorkspace: String? { defaults.string(forKey: activeKey) }

    func begin(_ workspace: URL) {
        defaults.set(workspace.path, forKey: recentKey)
        defaults.set(workspace.path, forKey: activeKey)
    }

    func finish() { defaults.removeObject(forKey: activeKey) }

    func shouldRetry(_ error: Error, resumable: Bool, attempts: Int) -> Bool {
        !cancelled && resumable && attempts < 2
            && [6, 9, 11, 134, 137, 139].contains((error as NSError).code)
    }
}
