use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

macro_rules! wire_enum {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $value)] $variant),+
        }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $value),+ }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl std::str::FromStr for $name {
            type Err = anyhow::Error;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    _ => anyhow::bail!("Unknown {}: {value}", stringify!($name)),
                }
            }
        }
    };
}

wire_enum! { PipelineStage {
    Import => "import",
    RegionalAssets => "regional_assets",
    Candidates => "candidates",
    ScoutBootstrap => "scout_bootstrap",
    ExpandProbes => "expand_probes",
    ScoutFinal => "scout_final",
    EarlyDocuments => "early_documents",
    Preview => "preview",
    FaceReview => "face_review",
    Freeze => "freeze",
    Observe => "observe",
    MainDocuments => "main_documents",
    Context => "context",
    Documents => "documents",
    Reconcile => "reconcile",
    Export => "export",
    Finished => "finished",
}}

wire_enum! { RunState {
    Pending => "pending",
    Running => "running",
    Recovering => "recovering",
    Interrupted => "interrupted",
    NeedsAttention => "needs_attention",
    AwaitingFaceReview => "awaiting_face_review",
    Complete => "complete",
    CompleteWithGaps => "complete_with_gaps",
    CompleteWithErrors => "complete_with_errors",
    BudgetExhausted => "budget_exhausted",
}}

// Executor states are distinct from the state of the overall run.
wire_enum! { PhaseState {
    Pending => "pending",
    Partial => "partial",
    Interrupted => "interrupted",
    NotStarted => "not_started",
    NotRun => "not_run",
    Complete => "complete",
    CompleteWithGaps => "complete_with_gaps",
    BudgetExhausted => "budget_exhausted",
}}

impl PhaseState {
    pub fn pending(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Partial | Self::Interrupted | Self::NotStarted | Self::NotRun
        )
    }
}

/// Keep each executor's wire payload intact, but validate its completion contract
/// before the controller advances the durable checkpoint.
pub struct PhaseOutcome {
    pub state: PhaseState,
    pub payload: Value,
}

impl PhaseOutcome {
    pub fn from_value(stage: PipelineStage, payload: Value) -> Result<Self> {
        let state = match stage {
            PipelineStage::RegionalAssets
            | PipelineStage::EarlyDocuments
            | PipelineStage::Preview
            | PipelineStage::FaceReview
            | PipelineStage::Observe
            | PipelineStage::MainDocuments
            | PipelineStage::Context
            | PipelineStage::Documents
            | PipelineStage::Reconcile => payload
                .get("state")
                .and_then(Value::as_str)
                .with_context(|| format!("Missing phase state for {stage}"))?
                .parse()
                .with_context(|| format!("Invalid phase state for {stage}"))?,
            // These executors return artifacts or summaries, not a phase status.
            PipelineStage::Import
            | PipelineStage::Candidates
            | PipelineStage::ScoutBootstrap
            | PipelineStage::ExpandProbes
            | PipelineStage::ScoutFinal
            | PipelineStage::Freeze
            | PipelineStage::Export => PhaseState::Complete,
            PipelineStage::Finished => anyhow::bail!("Finished is not an executable stage"),
        };
        Ok(Self { state, payload })
    }
}

impl RunState {
    pub fn resumable(self) -> bool {
        matches!(
            self,
            Self::Pending
                | Self::Running
                | Self::Recovering
                | Self::Interrupted
                | Self::NeedsAttention
        )
    }
}
