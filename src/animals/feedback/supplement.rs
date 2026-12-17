//! Read-only optional-review coverage after the frozen preview.
use super::*;

const VERSION: &str = "animal-review-supplement-1";

pub(super) struct Supplement {
    pub groups: Vec<Group>,
    pub revision: String,
    pub aliases: BTreeMap<String, String>,
    pub cannot_links: BTreeSet<(String, String)>,
    pub observations: usize,
}

pub(super) fn view(
    store: &Store,
    saved: &State,
    detections: &BTreeMap<String, Detection>,
) -> Result<Supplement> {
    // A bad/unavailable cache must not hide native detections or start work.
    // Bind even invalid bytes into the review revision so repair invalidates an
    // open editor. Prefer the unedited model membership when it is available.
    let base = store.get(MODEL_MEMBERSHIP)?;
    let current = store.get("animal_identity_current")?;
    let models: Vec<Membership> = [base.as_deref(), current.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(|text| serde_json::from_str::<Membership>(text).ok())
        .filter(|value| identity::validate_revision(value).is_ok())
        .collect();
    let cannot_links: BTreeSet<_> = models.iter().flat_map(|m| m.cannot_links.clone()).collect();
    let model = models
        .iter()
        .find(|m| saved.generation.as_ref().is_none_or(|g| g == &m.generation));
    // Old model aliases belong only to unedited, fully covered groups.
    // Never use a partial overlap to name the rest of a frozen preview.
    let mut by_member = BTreeMap::new();
    if let Some(model) = model {
        let mut query = store
            .db
            .prepare("SELECT key,value FROM state WHERE key GLOB 'animal_alias:*'")?;
        let names = query
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        if !names.is_empty() {
            for group in &model.groups {
                if let Some(alias) = names
                    .get(&format!("animal_alias:{}", group.id))
                    .filter(|s| !s.trim().is_empty())
                {
                    for member in &group.members {
                        by_member.insert(member, alias.clone());
                    }
                }
            }
        }
    }
    // A label restored by identity-only Undo takes precedence over a
    // dormant hide, just as it does for a participant-entered name.
    let mut aliases = BTreeMap::new();
    for g in &saved.groups {
        if g.label.is_none()
            && g.label_assertion.is_none()
            && g.identity_assertion.is_none()
            && let Some(name) = g.members.first().and_then(|id| by_member.get(id))
            && g.members.iter().all(|id| by_member.get(id) == Some(name))
        {
            aliases.insert(g.id.clone(), name.clone());
        }
    }
    let covered: BTreeSet<_> = saved.groups.iter().flat_map(|g| &g.members).collect();
    let mut remaining: BTreeSet<_> = detections
        .keys()
        .filter(|id| !covered.contains(id))
        .cloned()
        .collect();
    let original: BTreeSet<_> = detections
        .keys()
        .filter(|id| !saved.observations.contains(*id))
        .cloned()
        .collect();
    // Keep the boundaries of hidden late groups. Assess an entire proposed
    // model group before removing hidden members, otherwise a hide can make a
    // previously invalid cluster appear valid.
    let observations = original.len();
    let mut groups = Vec::new();
    for group in &saved.choices.late {
        if group.members.iter().any(|m| remaining.contains(m)) {
            remaining.retain(|m| !group.members.contains(m));
            groups.push(group.clone());
        }
    }
    let duplicate_iou = duplicate_iou(store, saved)?;
    if saved.ready {
        if let Some(model) = model {
            for group in &model.groups {
                let members: BTreeSet<_> = group.members.intersection(&original).cloned().collect();
                if members.is_empty()
                    || cannot_links
                        .iter()
                        .any(|(a, b)| members.contains(a) && members.contains(b))
                    || !members.iter().enumerate().all(|(i, a)| {
                        members
                            .iter()
                            .skip(i + 1)
                            .all(|b| compatible(&detections[a], &detections[b], duplicate_iou))
                    })
                {
                    continue;
                }
                let members: BTreeSet<_> = members.intersection(&remaining).cloned().collect();
                if members.is_empty() {
                    continue;
                }
                remaining.retain(|id| !members.contains(id));
                let label = members.first().and_then(|id| by_member.get(id)).cloned();
                groups.push(make_group(members, Some(&model.generation), label)?);
            }
        }
        for id in remaining {
            groups.push(make_group(BTreeSet::from([id]), None, None)?);
        }
    }
    groups.sort_by(|a, b| a.id.cmp(&b.id));
    // Species/boxes are edit guards even when only a group's first thumbnail is
    // displayed. No appearance vectors, asset/model preparation or inference.
    let guards: Vec<_> = detections
        .values()
        .map(|d| {
            (
                &d.id,
                &d.source_id,
                &d.generation,
                &d.box_normalized,
                &d.species_candidates,
            )
        })
        .collect();
    // Legacy aliases can change independently of either model cache.
    let revision = crate::prediction::fingerprint(&(
        VERSION,
        base,
        current,
        duplicate_iou,
        guards,
        &groups,
        &aliases,
    ))?;
    Ok(Supplement {
        groups,
        aliases,
        revision,
        cannot_links,
        observations,
    })
}

fn make_group(
    members: BTreeSet<String>,
    generation: Option<&str>,
    label: Option<String>,
) -> Result<Group> {
    Ok(Group {
        id: format!("AR{}", hash(&(VERSION, generation, &members))?),
        members,
        label,
        predecessors: BTreeSet::new(),
        identity_assertion: None,
        label_assertion: None,
    })
}
