//! An explicitly requested, saved-evidence relationship pass. It has a separate
//! fixed allowance for targeted relationship scenes and comparisons. It never
//! refills the original run or dispatches native, enrichment or map work.
use super::{
    comparison, fingerprint, index, jobs, policy, publication, relationship_scene, review, scope,
};
use crate::{model::Progress, store::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

pub const VERSION: &str = "relationship-refinement-pass-1";
const PLAN_PREFIX: &str = "relationship-refinement-plan:";
const MAX_PLAN_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema_version: String,
    pub policy_version: String,
    pub parent_publication_id: String,
    pub parent_basis_hash: String,
    pub scope_revision: String,
    pub base_input_revision: String,
    pub scenes: relationship_scene::Plan,
    pub model_version: String,
    pub comparison_contract: String,
    pub candidate_policy: String,
    pub ranker: String,
}
impl Plan {
    fn key(&self) -> Result<String> {
        // Publications and model assessments are outputs. Neither grants a new
        // pass when the same analytical questions are explicitly resumed.
        Ok(format!(
            "{}{}",
            jobs::COMPARISON_PASS_PREFIX,
            fingerprint(&(
                VERSION,
                &self.scope_revision,
                &self.base_input_revision,
                &self.scenes.input_revision,
                &self.model_version,
                &self.comparison_contract,
                &self.candidate_policy,
                &self.ranker,
            ))?
        ))
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == VERSION && self.policy_version == self.key()?,
            "Invalid relationship refinement plan"
        );
        ensure!(
            !self.parent_publication_id.is_empty()
                && !self.parent_basis_hash.is_empty()
                && !self.scope_revision.is_empty()
                && !self.base_input_revision.is_empty(),
            "Incomplete relationship refinement lineage"
        );
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_PLAN_BYTES,
            "Relationship refinement plan exceeds metadata bound"
        );
        Ok(())
    }
}

pub fn saved(store: &Store, policy_version: &str) -> Result<Option<Plan>> {
    // Validate the reserved policy namespace even when no saved plan exists.
    jobs::ledger_for_policy(store, policy_version)?;
    let Some(body) = store.get(&format!("{PLAN_PREFIX}{policy_version}"))? else {
        return Ok(None);
    };
    ensure!(
        body.len() <= MAX_PLAN_BYTES,
        "Relationship refinement plan exceeds metadata bound"
    );
    let plan: Plan = serde_json::from_str(&body)?;
    plan.validate()?;
    ensure!(
        plan.policy_version == policy_version,
        "Relationship refinement plan key mismatch"
    );
    Ok(Some(plan))
}

/// Only this explicit entry point freezes supplemental effort. Repeated calls
/// with unchanged policy, owner/names and question inputs reuse the saved pass.
pub fn run(
    store: &Store,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    let before = store.revision_token()?;
    let parent = publication::load(store, None)?.manifest;
    // Build from original saved image/native/text inputs. Scene augmentation and
    // comparison output are deliberately absent from the pass identity.
    let (base_input_revision, scope_revision, scenes) = {
        let mut base = index::build(store)?;
        review::apply_bindings(store, &mut base)?;
        scope::configure(store, &mut base, &[])?;
        if base
            .scope
            .as_ref()
            .is_none_or(|scope| scope.owner.is_none())
        {
            return Ok(
                json!({"schema_version":VERSION,"state":"owner_required","reason":"Mark one person as you before refining relationships","publication_id":parent.publication_id}),
            );
        }
        let scenes = relationship_scene::refinement_selection_from_index(store, &base)?;
        (
            base.analytical_revision()?,
            scope::identity_revision(&base)?.context("Missing dossier selection revision")?,
            scenes,
        )
    };
    let mut proposed = Plan {
        schema_version: VERSION.into(),
        policy_version: String::new(),
        parent_publication_id: parent.publication_id,
        parent_basis_hash: parent.basis_hash,
        scope_revision,
        base_input_revision,
        scenes,
        model_version: parent.model_version,
        comparison_contract: policy::COMPARISON.into(),
        candidate_policy: policy::CANDIDATES.into(),
        ranker: policy::RANKER.into(),
    };
    proposed.policy_version = proposed.key()?;
    proposed.validate()?;
    let plan = store.write(|tx| {
        ensure!(store.revision_token()? == before, "Saved evidence changed while preparing relationship refinement; resume with current evidence");
        let plan = if let Some(saved) = saved(store, &proposed.policy_version)? {
            saved
        } else {
            tx.set(&format!("{PLAN_PREFIX}{}", proposed.policy_version), &serde_json::to_string(&proposed)?)?;
            proposed.clone()
        };
        let sources: BTreeSet<_> = plan.scenes.sources.iter().map(|s| s.source_id.clone()).collect();
        jobs::freeze_comparison_pass(tx, &plan.policy_version, &sources)?;
        Ok(plan)
    })?;
    jobs::recover_for_policy(store, &plan.policy_version)?;
    let scenes = relationship_scene::run(
        store,
        inference,
        model,
        &plan.policy_version,
        &plan.scenes,
        &mut progress,
    )?;
    let comparison = {
        let (index, mut predictions) = {
            let (index, dossier) = publication::derive(store)?;
            (index, dossier.predictions)
        };
        predictions.retain(|p| p.domain == "relationships" && scope::allows_prediction(&index, p));
        comparison::compare_under_policy(
            store,
            &index,
            &mut predictions,
            inference,
            model,
            &plan.policy_version,
            &mut progress,
        )?
    };
    // This publication route does not plan, dispatch or refill map work.
    let publication = publication::export_with_checkpoint(store, || Ok(()))?;
    let ledger = jobs::ledger_for_policy(store, &plan.policy_version)?
        .context("Missing registered comparison allowance")?;
    let scene_status = serde_json::to_value(&scenes)?;
    let state = if comparison.failed > 0 || scene_status["failed"].as_u64().unwrap_or(0) > 0 {
        "complete_with_errors"
    } else if comparison.fallback > 0
        || scene_status["fallback"].as_u64().unwrap_or(0) > 0
        || scene_status["deferred"].as_u64().unwrap_or(0) > 0
        || scene_status["uncovered_pairs"].as_u64().unwrap_or(0) > 0
    {
        "complete_with_gaps"
    } else {
        "complete"
    };
    let charged = ledger
        .text_charged_ms
        .saturating_add(ledger.followup_charged_ms);
    let result = json!({"schema_version":VERSION,"state":state,"plan":plan,"scenes":scene_status,"comparison":comparison,"budget":ledger,
        "shared_runtime_limit_ms":1_200_000,"shared_runtime_charged_ms":charged,"shared_runtime_remaining_ms":1_200_000u64.saturating_sub(charged),
        "scene_runtime_limit_ms":600_000,"publication":publication});
    store.write(|tx| {
        tx.set(
            &format!("relationship-refinement-status:{}", plan.policy_version),
            &serde_json::to_string(&result)?,
        )
    })?;
    Ok(result)
}
