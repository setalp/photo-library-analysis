import Foundation

extension AtlasModel {
    func refreshPublicationStatus() async {
        guard let source = workspace else { return }
        guard
            let data = try? await client.call(workspace: source, arguments: ["publication-status"]),
            let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            source == workspace, !Task.isCancelled
        else { return }
        if value["dossier_available"] as? Bool == true {
            savedReport = source.appendingPathComponent("dossier.md")
        }
    }
}
