//! Local, evidence-addressed profiles. Document subjects and face identities are
//! separate entities; a name match never establishes document ownership.
pub mod context;
pub mod discovery;
pub mod document_policy;
pub mod extraction;
pub mod guesses;
mod literal_documents;
pub(crate) mod occasions;
pub mod questions;
pub mod relationships;
mod synthesis_audit;
use crate::{
    evidence, grounding::Grounded, model::digest, profile, scouting, store::Store, visual,
};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-connected-profile-5";
pub mod presentation;

pub use types::{Claim, Entity, Fact, Profile};

fn id(prefix: &str, value: impl Serialize) -> String {
    format!(
        "{prefix}-{}",
        &digest(&serde_json::to_vec(&value).unwrap())[..24]
    )
}
fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}
fn period(ids: &[String], dates: &BTreeMap<String, String>) -> String {
    let days: BTreeSet<_> = ids.iter().filter_map(|id| dates.get(id)).collect();
    match (days.first(), days.last()) {
        (Some(a), Some(b)) if a == b => format!("Captured {a}"),
        (Some(a), Some(b)) => format!("Observed {a} – {b}"),
        _ => "Capture date unresolved".into(),
    }
}
fn new_claim(
    domain: &str,
    subjects: Vec<String>,
    title: String,
    detail: String,
    status: &str,
    sources: Vec<String>,
    dates: &BTreeMap<String, String>,
) -> Claim {
    Claim {
        id: String::new(),
        domain: domain.into(),
        predicate: domain.into(),
        subjects,
        title,
        detail,
        status: status.into(),
        period: period(&sources, dates),
        source_ids: sources,
        fact_ids: vec![],
        support: Value::Null,
        alternatives: vec![],
        contradictions: vec![],
        attribution: "unresolved".into(),
        transcription: "not applicable".into(),
        sensitive: false,
        basis: String::new(),
        review: None,
        best_guess: None,
        context: Value::Null,
    }
}

/// Facts preserve literal values. Only explicit printed labels receive a type.
pub fn build(store: &Store) -> Result<Profile> {
    let _snapshot = store.snapshot()?;
    let (mut profile, scope) = assemble_evidence(store)?;
    if !crate::workflow::pipeline::reviewed(store)? {
        return Ok(profile);
    }
    let findings = crate::reconcile::profile_findings(store, &profile)?;
    let mut proposed = 0;
    for claim in &mut profile.claims {
        if claim.sensitive || claim.review.is_some() {
            continue;
        }
        let Some(rows) = findings.get(&claim.id) else {
            continue;
        };
        for row in rows {
            let Some(description) = row["description"].as_str() else {
                continue;
            };
            let names: Vec<_> = row["person_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|id| {
                    profile
                        .entities
                        .iter()
                        .find(|e| e.id == id && e.kind == "person")
                        .map(|e| e.label.as_str())
                })
                .collect();
            let mut description = description.to_string();
            for (i, label) in names.iter().enumerate().rev() {
                if let Some(label) = label {
                    description = description.replace(&format!("Person {}", i + 1), label);
                }
            }
            // The claim already has a source-scoped alternative; unverified model
            // alternatives must not survive when the proposed reading is narrowed.
            claim.context["synthesis"] = json!({"description":description,"source_ids":row["source_ids"],"status":row["status"],"conflicting_source_ids":row["conflicting_source_ids"],"narrative":row["narrative"]});
            proposed += 1;
        }
    }
    synthesis_audit::check(&mut profile, &scope, proposed)?;
    profile.revision = id(
        "profile",
        (&profile.revision, &profile.claims, &profile.coverage),
    );
    Ok(profile)
}

pub(crate) fn build_evidence(store: &Store) -> Result<Profile> {
    Ok(assemble_evidence(store)?.0)
}

mod assembly;
mod export;
mod facts;
mod feedback;
mod types;
use assembly::assemble_evidence;
pub use export::{export, publish_profile};
pub use facts::{document_facts, literal_kind};
pub use feedback::review;
use feedback::{active_reviews, apply_claim_review, reviews};

use export::escape;

mod activities;
use activities::add_activities;
