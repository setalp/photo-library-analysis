import Foundation

@main struct CheckPipelineStatus {
    static func main() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let empty = try decoder.decode(
            PipelineStatus.self, from: Data(#"{"available":false}"#.utf8))
        precondition(!empty.available && empty.plan == nil)
        let data = Data(
            #"{"available":true,"identity_review_ready":true,"resumable":false,"remaining_estimate_seconds":null,"plan":{"state":"awaiting_face_review","stage":"face_review","percent":1,"completed":["import","preview"],"forecast":null}}"#
                .utf8)
        let status = try decoder.decode(PipelineStatus.self, from: data)
        precondition(status.plan?.stage == .faceReview)
        precondition(status.plan?.state == .awaitingFaceReview)
        precondition(status.plan?.completed == [.import, .preview])
        let regional=try decoder.decode(PipelineStatus.self,from:Data(#"{"available":true,"plan":{"version":"atlas-feedback-dossier-4","state":"running","stage":"regional_assets","percent":1,"completed":["import"]}}"#.utf8))
        precondition(regional.plan?.stage == .regionalAssets)
        precondition(regional.plan?.version == "atlas-feedback-dossier-4")
        let invalid = Data(
            String(decoding: data, as: UTF8.self).replacingOccurrences(
                of: "face_review", with: "unknown_phase"
            ).utf8)
        precondition((try? decoder.decode(PipelineStatus.self, from: invalid)) == nil)
        print(
            "Pipeline wire contract passed: absent run, saved review, null forecast and invalid state."
        )
    }
}
