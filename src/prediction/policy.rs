//! Frozen engineering ceilings, not measured quality thresholds.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const PIPELINE: &str = "atlas-automatic-dossier-2";
pub const CANDIDATES: &str = "candidate-policy-v4";
pub const EFFORT: &str = "analysis-effort-v1";
pub const COMPARISON: &str = "hypothesis-comparison-v7";
pub const ENRICHMENT: &str = "source-text-enrichment-v1";
pub const RANKER: &str = "hypothesis-ranker-v7";
pub const WORDING: &str = "dossier-wording-v4";
pub const COMPATIBILITY: &str = "role-compatibility-v2";
pub const CONTEXT_NEIGHBORS: usize = 32;
pub const CONTEXT_CANDIDATES: usize = 64;
pub const MAX_CANDIDATES: usize = 8;
pub const MAX_EVIDENCE_ROWS: usize = 16;
pub const MAX_EXAMPLES: usize = 8;
pub const INPUT_TOKENS: usize = 6144;
pub const COMPARISON_OUTPUT_TOKENS: usize = 900;
pub const ENRICHMENT_OUTPUT_TOKENS: usize = 1400;
/// Thinking before the constrained answer. Input, thought and answer must fit
/// the worker's 8,192-token context: 6144 + 300 + 900. The V4 profile closes a
/// thought that reaches the budget and still answers from it; V2 (older workers)
/// fails such a thought and the plain request runs without reasoning.
pub const REASONING_PROFILE: &str = "gemma4-thought-json-v4";
pub const FALLBACK_REASONING_PROFILE: &str = "gemma4-thought-json-v2";
pub const REASONING_TOKENS: usize = 300;
/// OCR at or above this recognizer score is used as an ordinary reading.
/// Guess-first default; lower scores stay marked uncertain.
pub const OCR_USABLE_CONFIDENCE: f64 = 0.5;
pub const MAX_ATTEMPTS: usize = 2;
pub const TRANCHE: usize = 6;
pub const MODEL_DEADLINE_MS: u64 = 360_000;
pub const NATIVE_DEADLINE_MS: u64 = 90_000;
pub const STARTUP_DEADLINE_MS: u64 = 240_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffortPolicy {
    pub version: String,
    pub main_target: usize,
    pub eligible_sources: BTreeSet<String>,
    pub additional_sources: usize,
    pub discovery_rounds: usize,
    pub broad_reserve: usize,
    pub native_sources: usize,
    pub comparisons: usize,
    pub initial_comparisons: usize,
    pub enrichments: usize,
    pub initial_enrichments: usize,
    pub repairs: usize,
    pub followup_runtime_ms: u64,
    pub text_runtime_ms: u64,
}
/// Photo count at or below which the text allowance is not split in half.
const SMALL_LIBRARY: usize = 30;
impl EffortPolicy {
    pub fn freeze(main_target: usize, eligible_sources: BTreeSet<String>) -> Self {
        let u = eligible_sources.len();
        let b = u.min(main_target.div_ceil(10).clamp(6, 64));
        let h = main_target.div_ceil(4).clamp(12, 96);
        // A small library still has a handful of documents worth reading in
        // full: its floor covers them and the first pass may use all of it.
        let small = main_target <= SMALL_LIBRARY;
        let j = if small {
            12
        } else {
            main_target.div_ceil(20).clamp(4, 24)
        };
        Self {
            version: EFFORT.into(),
            main_target,
            eligible_sources,
            additional_sources: b,
            discovery_rounds: b.div_ceil(6),
            broad_reserve: b.div_ceil(5),
            native_sources: u.min((3 * b).max(24)),
            comparisons: h,
            initial_comparisons: if small { h } else { h / 2 },
            enrichments: j,
            initial_enrichments: if small { j } else { j / 2 },
            repairs: (h + j).div_ceil(5),
            followup_runtime_ms: 1_800_000,
            text_runtime_ms: 5_400_000,
        }
    }
}
