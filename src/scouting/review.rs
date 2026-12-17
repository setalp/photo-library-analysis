//! Participant decisions are expressed in the coordinate system of the evidence.
//! The group key is a handle for the UI, never sufficient authority to replay an edit.
use super::*;

type Members = BTreeSet<String>;
fn members(p: &Person) -> Members {
    p.faces.iter().map(|f| f.id.clone()).collect()
}

#[derive(Serialize, Deserialize)]
pub(super) struct Decision {
    keep: String,
    before: Vec<Members>,
    excluded: Members,
    retained: Members,
    separate: Members,
    label: Option<String>,
    owner: Option<bool>,
    dismissals: Vec<Rejection>,
    // Automatic refinement has an explicit "keep" anchor. If that refinement
    // is undone, an isolated label can still refer to its original anchor.
    anchor: Option<Members>,
}
pub(super) fn apply_decision(
    groups: &mut Vec<Person>,
    seq: i64,
    d: Decision,
    replay: &mut feedback_replay::Replay,
) -> Result<Option<String>> {
    if d.before.is_empty() {
        if d.keep.is_empty() {
            for p in groups {
                p.owner = false;
            }
        }
        return Ok(None);
    }
    let mut inputs = Vec::new();
    for ids in &d.before {
        let matches = |ids: &Members| {
            groups.iter().position(|p| {
                p.faces.len() == ids.len() && p.faces.iter().all(|f| ids.contains(&f.id))
            })
        };
        let index = matches(ids)
            .or_else(|| d.anchor.as_ref().and_then(matches))
            .context(
                "This would move a later decision to a different person. Undo that decision first.",
            )?;
        inputs.push(index);
    }
    let primary = inputs[0];
    let mut result = groups[primary].clone();
    for &i in &inputs[1..] {
        let other = &groups[i];
        result.faces.extend(other.faces.iter().cloned());
        // Selective Undo may have restored a secondary name. Inherit
        // unambiguous metadata from the resolved inputs at replay time.
        if d.label.is_none()
            && let Some(name) = &other.label
        {
            ensure!(
                result.label.as_ref().is_none_or(|n| n == name),
                "Undo would merge different names. Undo the merge first."
            );
            result.label = Some(name.clone());
        }
        result.owner |= other.owner;
        result.basis = "participant-merge".into();
    }
    let mut children = Vec::new();
    result.faces.retain(|f| {
        if !d.separate.contains(&f.id) {
            return true;
        }
        children.push(Person::new(
            format!("PS{seq}-{}", f.id),
            vec![f.clone()],
            "participant-split",
        ));
        false
    });
    let actual = members(&result);
    ensure!(
        actual == d.retained || d.anchor.as_ref() == Some(&actual),
        "Cannot reproduce intended face membership"
    );
    if let Some(label) = d.label {
        result.label = (!label.is_empty()).then_some(label);
    }
    if let Some(owner) = d.owner {
        if owner {
            for p in groups.iter_mut() {
                p.owner = false;
            }
        }
        result.owner = owner || (inputs.len() > 1 && result.owner);
    }
    if !d.separate.is_empty() {
        // These are ranking hints only. Every individual cut is a
        // separate group, including with respect to the other cuts.
        replay.separated.push(Rejection {
            left: actual
                .into_iter()
                .chain(d.separate.iter().cloned())
                .collect(),
            right: d.separate,
        });
    }
    let target = result.id.clone();
    groups[primary] = result;
    inputs[1..].sort_unstable();
    for &i in inputs[1..].iter().rev() {
        groups.remove(i);
    }
    groups.extend(children);
    Ok(Some(target))
}

fn sequence(store: &Store) -> Result<i64> {
    Ok(store
        .db
        .query_row("SELECT COALESCE(max(seq),0) FROM feedback", [], |row| {
            row.get(0)
        })?)
}

fn revision(store: &Store, groups: &[(bool, Person)]) -> Result<String> {
    let basis: Vec<_> = groups
        .iter()
        .map(|(hidden, p)| {
            (
                hidden,
                &p.id,
                &p.label,
                p.owner,
                members(p),
                &p.different_from,
            )
        })
        .collect();
    crate::prediction::fingerprint(&(
        &store.run_id,
        sequence(store)?,
        basis,
        crate::evidence::excluded(store)?,
    ))
}

pub fn review_groups(store: &Store, include_hidden: bool) -> Result<Value> {
    review_snapshot(store, include_hidden, false)
}
pub fn review_snapshot(store: &Store, include_hidden: bool, compact: bool) -> Result<Value> {
    let _read = store.snapshot()?;
    let all = catalog(store, false)?;
    let revision = revision(store, &all)?;
    let excluded = crate::evidence::excluded(store)?;
    let hidden: Members = all
        .iter()
        .filter(|(h, _)| *h)
        .map(|(_, p)| p.id.clone())
        .collect();
    let mut groups: Vec<_> = all
        .into_iter()
        .filter(|(h, _)| include_hidden || !*h)
        .map(|(_, mut p)| {
            p.faces.retain(|f| !excluded.contains(&f.asset));
            p.distinct_assets = p
                .faces
                .iter()
                .map(|f| &f.asset)
                .collect::<BTreeSet<_>>()
                .len();
            p
        })
        .filter(|p| !p.faces.is_empty())
        .collect();
    let names = tag_suggestions(store, &groups)?;
    let mut rows = Vec::new();
    for p in &mut groups {
        p.faces.sort_by_key(|f| f.low_quality());
        let mut row = if compact {
            let faces: Vec<_> = p
                .faces
                .iter()
                .map(|f| json!({"id":f.id,"asset":f.asset,"thumbnail":""}))
                .collect();
            json!({"id":p.id,"owner":p.owner,"label":p.label,"distinct_assets":p.distinct_assets,"different_from":p.different_from,"faces":faces})
        } else {
            serde_json::to_value(&*p)?
        };
        row["hidden"] = json!(hidden.contains(&p.id));
        row["suggested_name"] = json!(names.get(&p.id));
        rows.push(row);
    }
    let edits = active_edits(store)?;
    let last = edits
        .iter()
        .rev()
        .find(|(_, a, _)| a != "boundary")
        .filter(|(_, a, _)| a != "auto_group");
    Ok(
        json!({"revision":revision,"sequence":sequence(store)?,"groups":rows,"compact":compact,
        "undo_sequence":last.map(|e|e.0),"undo_action":last.map(|e|&e.1)}),
    )
}

pub fn review_thumbnails(
    store: &Store,
    ids: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    ensure!(ids.len() <= 24, "Too many face thumbnails");
    let mut out = BTreeMap::new();
    let mut query = store.db.prepare(
        "SELECT body FROM observations WHERE asset=? AND stage='faces' AND status='done'
         AND NOT EXISTS(SELECT 1 FROM exclusions WHERE asset=? AND active=1)",
    )?;
    for asset in ids.values().collect::<BTreeSet<_>>() {
        let row: Option<String> = query.query_row([asset, asset], |r| r.get(0)).optional()?;
        if let Some(row) = row {
            let body: Value = serde_json::from_str(&row)?;
            for (i, f) in body["faces"]
                .as_array()
                .context("Missing faces")?
                .iter()
                .enumerate()
            {
                let id = format!("F{}", &digest(format!("{asset}/{i}").as_bytes())[..24]);
                if ids.get(&id) == Some(asset) {
                    out.insert(id, f["thumbnail"].as_str().unwrap_or("").to_owned());
                }
            }
        }
    }
    Ok(out)
}

fn retained(primary: &Person, cuts: &[String], excluded: &Members) -> Result<Members> {
    let mut ids = members(primary);
    for id in cuts {
        ensure!(
            ids.remove(id),
            "Separate a face in the primary group only once"
        );
    }
    ensure!(
        primary
            .faces
            .iter()
            .any(|f| ids.contains(&f.id) && !excluded.contains(&f.asset)),
        "Keep at least one face"
    );
    Ok(ids)
}

fn field(body: &Value, key: &str) -> Result<Vec<String>> {
    body.get(key)
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map(|v| v.unwrap_or_default())
        .map_err(Into::into)
}

fn prepare_decision(
    store: &Store,
    persons: &[Person],
    action: &str,
    b: &Value,
) -> Result<Decision> {
    let excluded = crate::evidence::excluded(store)?;
    let find = |id: &str| {
        persons
            .iter()
            .find(|p| p.id == id)
            .context("Unknown person")
    };
    let mut cuts = field(b, "separate")?;
    let remove = if action == "merge" {
        vec![b["remove"].as_str().context("Choose a group")?.into()]
    } else {
        field(b, "remove")?
    };
    let dismiss = field(b, "dismissed")?;
    let mut label = b
        .get("label")
        .map(|v| {
            v.as_str()
                .context("Invalid name")
                .map(|s| s.trim().to_owned())
        })
        .transpose()?;
    if let Some(s) = &label {
        ensure!(
            s.chars().count() <= 120 && !s.chars().any(char::is_control),
            "Use up to 120 ordinary characters"
        );
    }
    let mut owner = b
        .get("owner")
        .map(|v| v.as_bool().context("Invalid owner"))
        .transpose()?;
    ensure!(
        action == "review_person" || (cuts.is_empty() && dismiss.is_empty() && owner.is_none()),
        "Unexpected review fields"
    );
    ensure!(
        matches!(action, "merge" | "merge_many" | "review_person") || remove.is_empty(),
        "Unexpected merge groups"
    );
    let primary = match action {
        "owner" if b.get("person") == Some(&Value::Null) => {
            return Ok(Decision {
                keep: String::new(),
                before: vec![],
                excluded,
                retained: Members::new(),
                separate: Members::new(),
                owner: Some(false),
                label: None,
                dismissals: vec![],
                anchor: None,
            });
        }
        "owner" | "name" => {
            if action == "owner" {
                owner = Some(true)
            } else {
                ensure!(label.is_some(), "Provide a name");
            }
            find(b["person"].as_str().context("Missing person")?)?
        }
        "split" => {
            let id = b["face"].as_str().context("Missing face")?;
            cuts = vec![id.into()];
            persons
                .iter()
                .find(|p| p.faces.iter().any(|f| f.id == id))
                .context("Unknown face")?
        }
        "merge" | "merge_many" | "review_person" => {
            ensure!(
                !remove.is_empty()
                    || (action == "review_person"
                        && (owner.is_some()
                            || label.is_some()
                            || !cuts.is_empty()
                            || !dismiss.is_empty())),
                "Make a change before saving"
            );
            find(b["keep"].as_str().context("Missing primary group")?)?
        }
        _ => anyhow::bail!("Unsupported identity feedback"),
    };
    let mut result = retained(primary, &cuts, &excluded)?;

    let mut inputs = vec![members(primary)];
    let mut used = Members::from([primary.id.clone()]);
    let mut names = BTreeSet::new();
    if let Some(name) = &primary.label {
        names.insert(name.clone());
    }
    let mut inherited_owner = primary.owner;
    let edits = active_edits(store)?;
    let rejected = rejections(&edits)?;
    let mut selected: Vec<_> = primary
        .faces
        .iter()
        .filter(|f| result.contains(&f.id))
        .cloned()
        .collect();
    for id in remove {
        let p = find(&id)?;
        ensure!(used.insert(id), "Each merge group must be distinct");
        ensure!(
            !conflicts(&selected, &p.faces, &rejected),
            "Selected groups were marked as different people"
        );
        selected.extend_from_slice(&p.faces);
        inputs.push(members(p));
        result.extend(members(p));
        inherited_owner |= p.owner;
        if let Some(name) = &p.label {
            names.insert(name.clone());
        }
    }
    if inputs.len() > 1 {
        if inherited_owner {
            owner = None;
        }
        if label.as_deref().is_none_or(str::is_empty) && b["clear_label"] != true {
            if names.len() > 1 {
                ensure!(
                    !b["expected_revision"].is_string(),
                    "Choose a name or explicitly clear it"
                );
                label = Some(String::new());
            } else {
                label = None;
            }
        }
    }
    if owner == Some(true) && b["expected_revision"].is_string() {
        ensure!(
            persons.iter().all(|p| !p.owner
                || used.contains(&p.id)
                || p.faces.iter().all(|f| excluded.contains(&f.asset))),
            "Someone else is already marked as you"
        );
    }
    let mut dismissals = Vec::new();
    for id in dismiss {
        let p = find(&id)?;
        // A dismissal may extend an existing rejection from one merge
        // input to the rest of the result.
        ensure!(used.insert(id), "Invalid dismissed match");
        dismissals.push(Rejection {
            left: result.clone(),
            right: members(p),
        });
    }
    let mut anchor = None;
    if action == "name" {
        for (_, _, body) in edits.iter().rev().filter(|(_, a, _)| a == "auto_group") {
            let merges: Vec<crate::face_clustering::Merge> =
                serde_json::from_value(body["merges"].clone())?;
            if let Some(merge) = merges.into_iter().find(|m| {
                m.keep == primary.id
                    && m.members
                        .iter()
                        .flat_map(|part| part.faces.iter().cloned())
                        .collect::<Members>()
                        == result
            }) {
                anchor = merge
                    .members
                    .into_iter()
                    .find(|m| m.person == primary.id)
                    .map(|m| m.faces.into_iter().collect());
                break;
            }
        }
    }
    // A pure dismissal is a constraint, not a membership change.
    if label.is_none() && owner.is_none() && cuts.is_empty() && inputs.len() == 1 {
        inputs.clear();
    }
    Ok(Decision {
        keep: primary.id.clone(),
        before: inputs,
        excluded,
        retained: result,
        separate: cuts.into_iter().collect(),
        label,
        owner,
        dismissals,
        anchor,
    })
}

#[derive(Serialize)]
pub struct Receipt {
    pub sequence: i64,
    pub revision: Option<String>,
    pub saved: bool,
}
pub fn feedback(store: &Store, action: &str, body: Value) -> Result<()> {
    feedback_with_receipt(store, action, body).map(|_| ())
}
pub fn feedback_with_receipt(store: &Store, action: &str, body: Value) -> Result<Receipt> {
    store.write(|tx| feedback_in(tx, action, body))
}
pub(crate) fn feedback_in(
    tx: &crate::store::WriteSession<'_>,
    action: &str,
    body: Value,
) -> Result<Receipt> {
    let store = tx.store();
    crate::workflow::pipeline::ensure_identity_review_open(store)?;
    let mut replay = feedback_replay::Replay::default();
    let all = replay_catalog(store, true, &mut replay)?;
    if let Some(expected) = body.get("expected_revision") {
        ensure!(
            expected == &revision(store, &all)?,
            "People changed. Reload and check your choices."
        );
    }
    let (hidden, visible): (Vec<_>, Vec<_>) = all.into_iter().partition(|(h, _)| *h);
    let persons: Vec<_> = visible.into_iter().map(|(_, p)| p).collect();
    match action {
        "auto_group" => {
            let merges = refinement_plan(store, &persons)?;
            ensure!(
                !merges.is_empty(),
                "No further groups meet the automatic matching safeguards"
            );
            record_feedback(tx, action, regrouping_feedback(&merges))?;
        }
        "hide" | "restore" => {
            let ids = if body.get("people").is_some() {
                field(&body, "people")?
            } else {
                vec![body["person"].as_str().context("Missing person")?.into()]
            };
            ensure!(
                !ids.is_empty() && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
                "Choose distinct groups"
            );
            for id in ids {
                let p = if action == "restore" {
                    hidden.iter().find(|(_, p)| p.id == id).map(|(_, p)| p)
                } else {
                    persons.iter().find(|p| p.id == id)
                }
                .context("Unknown person")?;
                ensure!(
                    action == "restore"
                        || (body["only_unnamed"] != true
                            && body.get("expected_revision").is_none())
                        || (!p.owner && p.label.is_none()),
                    "Only unnamed groups can be hidden"
                );
                let mut edit = json!({"person":id,"faces":members(p)});
                if action == "hide"
                    && (body["only_unnamed"] == true || body.get("expected_revision").is_some())
                {
                    edit["only_unnamed"] = json!(true);
                }
                // Only a hide which actually partitioned a reunited group
                // needs a boundary after Restore. An ordinary hide/restore
                // must leave an earlier split fully undoable.
                if action == "restore" {
                    let partitions: BTreeSet<_> = p
                        .faces
                        .iter()
                        .filter_map(|f| replay.partition_by_face.get(&f.id))
                        .collect();
                    if !partitions.is_empty() {
                        edit["partitions"] = json!(partitions);
                    }
                }
                record_feedback(tx, action, edit)?;
            }
        }
        "reject" => {
            let find = |v: &Value| {
                persons
                    .iter()
                    .find(|p| v == &p.id)
                    .context("Unknown person")
            };
            let l = find(&body["left"])?;
            let r = find(&body["right"])?;
            ensure!(
                l.id != r.id && !l.different_from.contains(&r.id),
                "Invalid rejection"
            );
            record_feedback(
                tx,
                action,
                json!({"version":2,"left":l.id,"right":r.id,"left_faces":members(l),"right_faces":members(r)}),
            )?;
        }
        "undo" | "undo_last" => {
            let edits = active_edits(store)?;
            let seq = if action == "undo_last" {
                edits
                    .iter()
                    .rev()
                    .find(|(_, a, _)| a != "boundary")
                    .map(|e| e.0)
            } else {
                body["seq"].as_i64()
            }
            .context("No identity edit is available to undo")?;
            ensure!(
                edits.iter().any(|e| e.0 == seq && e.1 != "boundary"),
                "Feedback action cannot be undone"
            );
            if edits.iter().any(|(n, action, body)| {
                *n > seq
                    && ((action == "reject" && body["version"] != 2)
                        || matches!(
                            action.as_str(),
                            "name" | "owner" | "merge" | "merge_many" | "review_person"
                        ))
            }) {
                anyhow::bail!(
                    "Undo the later legacy identity edits first. Their original membership is unavailable."
                );
            }
            record_feedback(tx, "undo", json!({"seq":seq}))?;
        }
        _ => {
            let decision = prepare_decision(store, &persons, action, &body)?;
            record_feedback(tx, "decision", serde_json::to_value(decision)?)?;
        }
    }
    // Reopen through the normal resolver before committing. Any dependent
    // operation which can no longer identify its subject rolls the write back.
    let after = catalog(store, false)?;
    let receipt = Receipt {
        sequence: sequence(store)?,
        revision: Some(revision(store, &after)?),
        saved: true,
    };

    Ok(receipt)
}
pub fn undo_last_checked(store: &Store, expected: Option<String>) -> Result<()> {
    let mut body = json!({});
    if let Some(revision) = expected {
        body["expected_revision"] = json!(revision);
    }
    feedback(store, "undo_last", body)
}
pub fn undo_last(store: &Store) -> Result<()> {
    undo_last_checked(store, None)
}

pub fn merge_suggestions(store: &Store, person: &str) -> Result<Value> {
    suggestions_for_review(store, person, None, &[])
}
pub fn suggestions_for_review(
    store: &Store,
    person: &str,
    expected: Option<&str>,
    cuts: &[String],
) -> Result<Value> {
    let _read = store.snapshot()?;
    let mut replay = feedback_replay::Replay::default();
    let groups = replay_catalog(store, false, &mut replay)?;
    let revision = revision(store, &groups)?;
    ensure!(
        expected.is_none_or(|r| r == revision),
        "People changed. Reload and check your choices."
    );
    let mut people: Vec<_> = groups
        .into_iter()
        .filter(|(h, _)| !*h)
        .map(|(_, p)| p)
        .collect();
    let excluded = crate::evidence::excluded(store)?;
    let primary = people
        .iter_mut()
        .find(|p| p.id == person)
        .context("Unknown person")?;
    let ids = retained(primary, cuts, &excluded)?;
    primary.faces.retain(|f| ids.contains(&f.id));
    let edits = active_edits(store)?;
    let rejected = rejections(&edits)?;
    feedback_replay::describe_people(&mut people, &rejected);
    let primary = people.iter().find(|p| p.id == person).unwrap();
    let names = tag_suggestions(store, &people)?;
    let mut ranked = Vec::new();
    let mut suggested = Vec::new();
    let mut matches = Vec::new();
    for p in &people {
        if p.id == person || primary.different_from.contains(&p.id) {
            continue;
        }
        let mut best = None;
        let mut strongest = None;
        let mut shared = false;
        for l in primary
            .faces
            .iter()
            .filter(|f| !excluded.contains(&f.asset))
        {
            for r in p.faces.iter().filter(|f| !excluded.contains(&f.asset)) {
                shared |= l.asset == r.asset;
                let score = cosine(&l.embedding, &r.embedding);
                if !score.is_finite() {
                    continue;
                }
                let pair = (score, &l.id, &r.id);
                if best.is_none_or(|(s, _, _)| score > s) {
                    best = Some(pair);
                }
                if !l.low_quality()
                    && !r.low_quality()
                    && strongest.is_none_or(|(s, _, _)| score > s)
                {
                    strongest = Some(pair);
                }
            }
        }
        if let Some(pair) = best {
            let strong = strongest.is_some_and(|(s, _, _)| s >= crate::face_clustering::STRONG)
                && !shared
                && !conflicts(&primary.faces, &p.faces, &replay.separated);
            let (score, l, r) = if strong { strongest.unwrap() } else { pair };
            let same = names
                .get(person)
                .is_some_and(|n| names.get(&p.id) == Some(n));
            let row = json!({"person_id":p.id,"reference_face":l,"candidate_face":r,"similarity":score,"strong":strong,"same_google_photos_name":same});
            matches.push((strong, score, same, &p.id, row));
        }
    }
    matches.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.total_cmp(&a.1))
            .then(b.2.cmp(&a.2))
            .then(a.3.cmp(b.3))
    });
    for (strong, score, same, _, row) in matches {
        if same || strong || (score >= 0.35 && suggested.len() < 12) {
            suggested.push(row.clone());
        }
        ranked.push(row);
    }
    Ok(
        json!({"person":person,"revision":revision,"suggested_name":names.get(person),"different_from":primary.different_from,"suggestions":suggested,"ranked":ranked,"basis":"visual ranking for review only"}),
    )
}
