use library_atlas::workflow::{
    pipeline,
    state::{PhaseOutcome, PhaseState, PipelineStage, RunState},
};
use serde_json::json;

#[test]
fn saved_workflow_keeps_existing_wire_values() {
    let original = json!({
        "version": pipeline::REVIEWED_VERSION, "archives": ["/fictional/takeout.zip"],
        "percent": 1.0, "native_digest": "native", "inference_digest": "worker",
        "model_digest": "model", "requested_max_seconds": null, "visual_max_seconds": null,
        "forecast": null, "stage": "face_review", "state": "awaiting_face_review",
        "started_ms": 1, "updated_ms": 2, "completed": ["import", "preview"],
        "outcomes": {}, "error": null, "recoveries": []
    });
    let plan: pipeline::Plan = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(plan.stage, PipelineStage::FaceReview);
    assert_eq!(plan.state, RunState::AwaitingFaceReview);
    assert!(!plan.state.resumable());
    assert_eq!(serde_json::to_value(plan).unwrap(), original);
    for stage in pipeline::STAGES
        .iter()
        .copied()
        .chain([PipelineStage::Finished])
    {
        let value = stage.as_str();
        assert_eq!(value.parse::<PipelineStage>().unwrap(), stage);
        assert_eq!(serde_json::to_value(stage).unwrap(), value);
    }
}

#[test]
fn unknown_stages_and_states_are_rejected_before_execution() {
    assert!(serde_json::from_value::<PipelineStage>(json!("obeserve")).is_err());
    assert!(serde_json::from_value::<RunState>(json!("done")).is_err());
    assert!(RunState::Interrupted.resumable());
    assert!(!RunState::CompleteWithErrors.resumable());
    assert!(!RunState::BudgetExhausted.resumable());
}

#[test]
fn phase_results_require_known_states_before_advancing() {
    for stage in [
        PipelineStage::EarlyDocuments,
        PipelineStage::Preview,
        PipelineStage::FaceReview,
        PipelineStage::Observe,
        PipelineStage::MainDocuments,
        PipelineStage::Context,
        PipelineStage::Documents,
        PipelineStage::Reconcile,
    ] {
        for invalid in [
            json!({}),
            json!({"state":null}),
            json!({"state":true}),
            json!({"state":"completed"}),
        ] {
            assert!(PhaseOutcome::from_value(stage, invalid).is_err(), "{stage}");
        }
        for state in [
            "pending",
            "partial",
            "interrupted",
            "not_started",
            "not_run",
        ] {
            let payload = json!({"state":state, "details":{"kept":true}});
            let outcome = PhaseOutcome::from_value(stage, payload.clone()).unwrap();
            assert!(outcome.state.pending());
            assert_eq!(outcome.payload, payload);
        }
        for state in [
            PhaseState::Complete,
            PhaseState::CompleteWithGaps,
            PhaseState::BudgetExhausted,
        ] {
            let payload = json!({"state":state, "details":{"kept":true}});
            let outcome = PhaseOutcome::from_value(stage, payload.clone()).unwrap();
            assert_eq!(outcome.state, state);
            assert!(!outcome.state.pending());
            assert_eq!(outcome.payload, payload);
        }
    }
}

#[test]
fn artifact_stages_preserve_payloads_without_inventing_a_state() {
    for stage in [
        PipelineStage::Import,
        PipelineStage::Candidates,
        PipelineStage::ScoutBootstrap,
        PipelineStage::ExpandProbes,
        PipelineStage::ScoutFinal,
        PipelineStage::Freeze,
        PipelineStage::Export,
    ] {
        let payload = json!({"artifact":"fixture", "complete":true});
        let outcome = PhaseOutcome::from_value(stage, payload.clone()).unwrap();
        assert_eq!(outcome.state, PhaseState::Complete);
        assert_eq!(outcome.payload, payload);
    }
    assert!(PhaseOutcome::from_value(PipelineStage::Finished, json!({})).is_err());
}
