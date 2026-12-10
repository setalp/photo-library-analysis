//! Read-only optional-review coverage after the frozen preview.
use super::*;

const VERSION: &str = "animal-review-supplement-1";

pub(super) struct Supplement {
    pub groups: Vec<Group>,
    pub revision: String,
    pub cannot_links: BTreeSet<(String, String)>,
    pub observations: usize,
    pub names: names::Names,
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
    let names = names::load(store, saved, detections, model)?;
    let covered: BTreeSet<_> = saved.groups.iter().flat_map(|g| &g.members).collect();
    let mut remaining: BTreeSet<_> = detections
        .keys()
        .filter(|id| !covered.contains(id))
        .cloned()
        .collect();
    let observations = detections
        .keys()
        .filter(|id| !saved.observations.contains(*id))
        .count();
    let mut groups = Vec::new();
    let duplicate_iou = duplicate_iou(store, saved)?;
    if saved.ready {
        if let Some(model) = model {
            for group in &model.groups {
                let members: BTreeSet<_> =
                    group.members.intersection(&remaining).cloned().collect();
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
                remaining.retain(|id| !members.contains(id));
                let label = store
                    .get(&format!("animal_alias:{}", group.id))?
                    .filter(|s| !s.trim().is_empty());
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
    Ok(Supplement {
        groups,
        revision: crate::prediction::fingerprint(&(
            VERSION,
            base,
            current,
            duplicate_iou,
            guards,
            &names.revision,
        ))?,
        cannot_links,
        observations,
        names,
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
        superseded_dossier_names: BTreeSet::new(),
    })
}
