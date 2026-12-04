import Foundation

extension AtlasModel {
    func discoverContext() {
        guard !working else { return }
        if waitForModel({ [weak self] in self?.discoverContext() }) { return }
        guard let modelDirectory else { return }
        busy = true
        analysisActive = true
        cancelled = false
        client.resetCancellation()
        error = nil
        Task {
            defer {
                busy = false
                analysisActive = false
            }
            do {
                _ = try await call([
                    "discover-context", "--native-worker", native.path, "--inference-worker",
                    inference.path, "--model", modelDirectory.path,
                ])
                await refresh()
                showingConnectedProfile = true
            } catch { self.error = error.localizedDescription }
        }
    }
}
