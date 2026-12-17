//! Frozen engineering ceilings, not measured quality thresholds.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const PIPELINE: &str = "atlas-automatic-dossier-2";
pub const CANDIDATES: &str = "candidate-policy-v4";
pub const EFFORT: &str = "analysis-effort-v1";
pub const COMPARISON: &str = "hypothesis-comparison-v8";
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
/// the worker's 8,192-token context: 6144 + 128 + 900. The V4 profile closes a
/// thought that reaches the budget and still answers from it; V2 (older workers)
/// fails such a thought and the plain request runs without reasoning.
pub const REASONING_PROFILE: &str = "gemma4-thought-json-v4";
pub const FALLBACK_REASONING_PROFILE: &str = "gemma4-thought-json-v2";
/// A real run's comparison thought always reached 300 tokens and looped over
/// a few phrases (53 distinct tokens) for a minute; the answer fields carry
/// their own reasoning, so the thought only needs room to order the evidence.
pub const REASONING_TOKENS: usize = 128;
/// Wall-clock cap on one comparison pass. A pass stops starting questions when
/// the next, at the pass's measured pace, would end past it; the rest keep
/// their deterministic assessment.
pub const COMPARISON_PASS_MS: u64 = 1_200_000;
/// OCR at or above this recognizer score is used as an ordinary reading.
/// Guess-first default; lower scores stay marked uncertain.
pub const OCR_USABLE_CONFIDENCE: f64 = 0.5;
/// A reading without a box cannot go through the low-confidence crop check.
pub(crate) fn reliable_ocr(row: &serde_json::Value) -> bool {
    let minimum = if crate::scouting::text_only(row) {
        0.8
    } else {
        OCR_USABLE_CONFIDENCE
    };
    row["confidence"]
        .as_f64()
        .is_some_and(|c| (minimum..=1.).contains(&c))
}

pub(crate) fn sensitive_field(field: &str) -> bool {
    matches!(
        field,
        "date_of_birth"
            | "identifier_value"
            | "bank_account"
            | "payment_card"
            | "phone"
            | "email"
            | "documentary_address"
    )
}
pub const MAX_ATTEMPTS: usize = 2;
pub const TRANCHE: usize = 6;
pub const MODEL_DEADLINE_MS: u64 = 360_000;
pub const NATIVE_DEADLINE_MS: u64 = 90_000;
pub const STARTUP_DEADLINE_MS: u64 = 240_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffortPolicy {
    pub version: String,
    /// The sample size the person chose (their percentage of the library),
    /// before the sample is focused. Every allowance below is a share of it,
    /// with a floor and a ceiling.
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
const MAX_DISCOVERY_ROUNDS: usize = 3;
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
            // Each round re-derives and republishes the dossier; a real run
            // spent over an hour on seven rounds. Three keep the follow-ups
            // that pay off without the long tail.
            discovery_rounds: b.div_ceil(6).min(MAX_DISCOVERY_ROUNDS),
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

    /// Follow-ups for a focused sample, whose first pass already analysed
    /// each named person's best photos with the owner. Measured on a real
    /// run, broad photos (uncovered episodes, text, animals) fed no finding,
    /// so there is no broad reserve: a follow-up only fetches photos of the
    /// owner with a named person whose question the first pass could not
    /// cover (see `discovery::select`). One round of one tranche at most.
    pub fn focused(mut self) -> Self {
        self.discovery_rounds = self.discovery_rounds.min(1);
        self.broad_reserve = 0;
        self.additional_sources = self.additional_sources.min(TRANCHE);
        self
    }
}
