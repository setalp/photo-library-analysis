use super::*;

pub(super) fn reviews(store: &Store) -> Result<Vec<Value>> {
    store.profile_reviews()
}
pub(super) fn active_reviews(rows: &[Value]) -> Vec<&Value> {
    let undone: BTreeSet<_> = rows
        .iter()
        .filter(|r| r["action"] == "undo")
        .filter_map(|r| r["target"].as_u64())
        .collect();
    rows.iter()
        .filter(|r| r["action"] != "undo" && !undone.contains(&r["seq"].as_u64().unwrap_or(0)))
        .collect()
}
pub(super) fn apply_claim_review(c: &mut Claim, effective: &[&Value]) {
    if let Some(r) = effective
        .iter()
        .rev()
        .find(|r| r["claim"] == c.id && r["basis"] == c.basis)
    {
        c.review = Some((*r).clone());
        c.status = match r["action"].as_str() {
            Some("confirm") | Some("correct") => "participant-confirmed",
            Some("reject") => "contradicted",
            _ => &c.status,
        }
        .into();
        if r["action"] == "correct" {
            c.best_guess = None;
            c.detail = r["text"].as_str().unwrap_or("").into();
            c.attribution = "participant correction; original evidence retained".into();
        }
        if r["action"] == "reject" {
            c.best_guess = None;
            c.contradictions.push(format!(
                "Participant rejected this claim: {}",
                r["text"].as_str().unwrap_or("")
            ));
        }
    }
}

pub fn review(store: &Store, action: &str, body: &Value) -> Result<Value> {
    review_prepared(store, action, body, || Ok(()))
}

fn review_prepared(
    store: &Store,
    action: &str,
    body: &Value,
    mut before_commit: impl FnMut() -> Result<()>,
) -> Result<Value> {
    for _ in 0..3 {
        let revision = store.revision_token()?;
        let snapshot = store.snapshot()?;
        let (rows, row, changed) = prepare_review(store, action, body)?;
        drop(snapshot);
        before_commit()?;
        let tx = store.edit()?;
        if store.revision_token()? != revision {
            tx.rollback()?;
            continue;
        }
        if changed {
            tx.save_profile_reviews(&rows)?;
        }
        tx.commit()?;
        return Ok(row);
    }
    anyhow::bail!("Evidence changed repeatedly while saving; refresh and retry the review")
}

fn prepare_review(store: &Store, action: &str, body: &Value) -> Result<(Vec<Value>, Value, bool)> {
    ensure!(
        [
            "confirm",
            "correct",
            "reject",
            "link_subject",
            "relationship",
            "place_role",
            "undo"
        ]
        .contains(&action),
        "Unknown profile review action"
    );
    let mut rows = reviews(store)?;
    let mut row = json!({"seq":rows.len()+1,"action":action,"origin":"participant","text":body["text"].as_str().unwrap_or("")});
    ensure!(
        row["text"].as_str().unwrap().chars().count() <= 1000,
        "Review text is too long"
    );
    if action == "undo" {
        let active = active_reviews(&rows);
        let last = active.last().context("No profile review to undo")?;
        row["target"] = last["seq"].clone();
    } else {
        let profile = build(store)?;
        if ["relationship", "place_role"].contains(&action) {
            relationships::prepare(store, &profile, action, body, &mut row)?;
        } else if action == "link_subject" {
            let subject = profile
                .entities
                .iter()
                .find(|e| e.kind == "document_subject" && body["subject"] == e.id)
                .context("Unknown document subject")?;
            let person = profile
                .entities
                .iter()
                .find(|e| e.kind == "person" && body["person"] == e.id)
                .context("Choose a visible person")?;
            row["subject"] = json!(subject.id);
            row["person"] = json!(person.id);
            row["person_signature"] = json!(person.signature);
            let excluded = evidence::excluded(store)?;
            row["faces"] = json!(
                scouting::people(store)?
                    .iter()
                    .find(|p| p.id == person.id)
                    .context("Person changed")?
                    .faces
                    .iter()
                    .filter(|f| !excluded.contains(&f.asset))
                    .map(|f| f.id.clone())
                    .collect::<Vec<_>>()
            );
        } else {
            let claim = profile
                .claims
                .iter()
                .find(|c| body["claim"] == c.id)
                .context("Claim is no longer active")?;
            ensure!(
                body["basis"] == claim.basis,
                "Evidence changed; refresh before reviewing"
            );
            if action == "confirm" {
                // Confirmation is idempotent: it must not erase a preceding
                // participant correction and restore the model's old guess.
                if claim.status == "participant-confirmed" {
                    return Ok((
                        rows,
                        claim
                            .review
                            .clone()
                            .unwrap_or_else(|| json!({"status":"already_confirmed"})),
                        false,
                    ));
                }
                if let Some(best) = &claim.best_guess {
                    ensure!(
                        body["interpretation"] == best.label,
                        "Refresh to see the current best guess before confirming it"
                    );
                }
            }
            if action == "correct" {
                ensure!(
                    !row["text"].as_str().unwrap().trim().is_empty(),
                    "A correction needs text"
                );
            }
            row["claim"] = json!(claim.id);
            row["basis"] = json!(claim.basis);
        }
    }
    rows.push(row.clone());
    Ok((rows, row, true))
}

#[cfg(test)]
mod transaction_tests {
    use super::*;

    #[test]
    fn concurrent_review_is_retained_when_prepared_undo_retries() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        let first = json!({"seq":1,"action":"correct","text":"first"});
        store
            .write(|tx| tx.save_profile_reviews(std::slice::from_ref(&first)))
            .unwrap();
        let other = Store::open_live(root.path()).unwrap();
        let mut calls = 0;
        let undo = review_prepared(&store, "undo", &json!({}), || {
            calls += 1;
            if calls == 1 {
                other.write(|tx| {
                    tx.save_profile_reviews(&[
                        first.clone(),
                        json!({"seq":2,"action":"correct","text":"second"}),
                    ])
                })?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(undo["seq"], 3);
        assert_eq!(undo["target"], 2);
        let rows = reviews(&store).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["text"], "second");
    }
}
