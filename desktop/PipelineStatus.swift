import Foundation

enum PipelineStage: String, Codable, Sendable {
    case `import` = "import"
    case regionalAssets = "regional_assets"
    case candidates = "candidates"
    case scoutBootstrap = "scout_bootstrap"
    case expandProbes = "expand_probes"
    case scoutFinal = "scout_final"
    case earlyDocuments = "early_documents"
    case preview = "preview"
    case faceReview = "face_review"
    case freeze = "freeze"
    case observe = "observe"
    case mainDocuments = "main_documents"
    case context = "context"
    case documents = "documents"
    case reconcile = "reconcile"
    case export = "export"
    case finished = "finished"
}

enum RunState: String, Codable, Sendable {
    case pending = "pending"
    case running = "running"
    case recovering = "recovering"
    case interrupted = "interrupted"
    case needsAttention = "needs_attention"
    case awaitingFaceReview = "awaiting_face_review"
    case complete = "complete"
    case completeWithGaps = "complete_with_gaps"
    case completeWithErrors = "complete_with_errors"
    case budgetExhausted = "budget_exhausted"

    var isFinished: Bool {
        switch self {
        case .complete, .completeWithGaps, .completeWithErrors, .budgetExhausted: true
        default: false
        }
    }
}

struct PipelineStatus: Decodable, Sendable {
    let available: Bool
    let identityReviewReady: Bool?
    /// The face scan read the sampled photos (some may be unreadable) and
    /// found no face at all, hidden or not: the only case the engine
    /// continues without anyone marked “This is me”.
    let noFacesFound: Bool?
    let resumable: Bool?
    /// The workers or model the app would resume with differ from the
    /// run's pins: the run cannot continue and its review is closed.
    let pinsChanged: Bool?
    let remainingEstimateSeconds: Double?
    let remainingEstimateKind: String?
    let estimateBasis: String?
    let machineSlowed: Bool?
    let unobservedPhotos: Int?
    let plan: Plan?

    struct Plan: Decodable, Sendable {
        let version: String?
        let state: RunState
        let stage: PipelineStage
        let percent: Double
        let completed: [PipelineStage]
        /// Why the run stopped, in words the app shows as they are.
        let error: String?
    }
}
