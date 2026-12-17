//! Resolve the participants' assertions against immutable physical evidence.
//! Always check the whole proposed card, including detection-only sightings,
//! before allowing extra model sightings or joining physical groups.
use super::*;
use changes::Constraints;
type Ids = BTreeSet<String>;

fn guards(
    store: &Store,
    saved: &State,
    base: Option<&Membership>,
) -> Result<(Constraints, BTreeMap<String, Detection>)> {
    let detections = super::super::detections_for_review(store, 0)?
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let mut veto = base.map(|m| m.cannot_links.clone()).unwrap_or_default();
    for key in [MODEL_MEMBERSHIP, "animal_identity_current"] {
        if let Some(text) = store.get(key)?
            && let Ok(m) = serde_json::from_str::<Membership>(&text)
            && identity::validate_revision(&m).is_ok()
        {
            veto.extend(m.cannot_links);
        }
    }
    Ok((
        Constraints::new(store, saved, &detections, &veto)?,
        detections,
    ))
}

fn part(
    base: &Membership,
    members: Ids,
    origins: &[&identity::Group],
    edited: Option<&Group>,
) -> Result<identity::Group> {
    if edited.is_none() && origins.len() == 1 && origins[0].members == members {
        return Ok(origins[0].clone());
    }
    let id = if let Some(g) = edited {
        display_id(&base.generation, &g.id)?
    } else {
        format!(
            "AI{}",
            hash(&(
                "review-partition-v1",
                &base.generation,
                &origins[0].id,
                &members
            ))?
        )
    };
    let revision = hash(&(&base.generation, &id, &members))?;
    Ok(identity::Group {
        id,
        generation: base.generation.clone(),
        members,
        predecessors: origins
            .iter()
            .map(|g| g.membership_revision.clone())
            .filter(|r| r != &revision)
            .collect(),
        membership_revision: revision,
    })
}

fn valid(ids: &Ids, c: &Constraints, rows: &BTreeMap<String, Detection>) -> bool {
    !c.invalid(ids)
        && ids
            .iter()
            .filter_map(|id| rows.get(id))
            .map(species)
            .collect::<Ids>()
            .len()
            <= 1
}

pub fn bridge(store: &Store, base: &Membership) -> Result<Membership> {
    bridge_with(store, base, report_state(store)?.as_ref())
}
fn bridge_with(store: &Store, base: &Membership, saved: Option<&State>) -> Result<Membership> {
    let Some(saved) = saved else {
        return Ok(base.clone());
    };
    let (c, rows) = guards(store, saved, Some(base))?;
    let generation_ok = saved
        .generation
        .as_ref()
        .is_none_or(|g| g == &base.generation);
    let mut hidden = saved.choices.hidden.clone();
    for claim in saved.groups.iter().filter(|g| g.label.is_some()) {
        hidden.retain(|m, _| !claim.members.contains(m));
    }
    let claims: Vec<_> = saved
        .groups
        .iter()
        .filter(|g| {
            g.label.is_some()
                || (g.identity_link().is_some()
                    && !g.members.iter().any(|id| hidden.contains_key(id)))
        })
        .collect();
    let mut result = base.clone();
    result.groups.clear();
    let mut assigned = Ids::new();
    let mut families = BTreeMap::new();
    for claim in &claims {
        let origins: Vec<_> = base
            .groups
            .iter()
            .filter(|g| !g.members.is_disjoint(&claim.members))
            .collect();
        if origins.is_empty() {
            continue;
        }
        let explicit: Ids = origins
            .iter()
            .flat_map(|g| g.members.intersection(&claim.members).cloned())
            .collect();
        if !generation_ok || !valid(&claim.members, &c, &rows) {
            // Keep original physical identities separate. A model containing
            // conflicting or differently named observations must be partitioned.
            for g in origins {
                let own: Ids = g.members.intersection(&claim.members).cloned().collect();
                let parts = if valid(&own, &c, &rows) {
                    vec![own]
                } else {
                    own.into_iter().map(|id| Ids::from([id])).collect()
                };
                for piece in parts {
                    assigned.extend(piece.iter().cloned());
                    result.groups.push(part(base, piece, &[g], None)?);
                }
            }
            continue;
        }
        let mut joined = explicit;
        // Never create a second link between two sets of bystanders. An
        // existing uncontested physical group may supply additional members.
        if let [g] = &origins[..]
            && !claims
                .iter()
                .any(|r| r.id != claim.id && !g.members.is_disjoint(&r.members))
        {
            let extra: Ids = g
                .members
                .iter()
                .filter(|id| !hidden.contains_key(*id))
                .cloned()
                .collect();
            let proposed = claim.members.union(&extra).cloned().collect();
            if valid(&proposed, &c, &rows) {
                joined = extra;
            }
        }
        assigned.extend(joined.iter().cloned());
        let group = part(
            base,
            joined,
            &origins,
            claim.identity_link().map(|_| *claim),
        )?;
        let family: Ids = group.members.union(&claim.members).cloned().collect();
        families.insert(group.id.clone(), family);
        result.groups.push(group);
    }
    for g in &base.groups {
        let remaining: Ids = g
            .members
            .difference(&assigned)
            .filter(|m| !hidden.contains_key(*m))
            .cloned()
            .collect();
        if remaining.is_empty() {
            continue;
        }
        if valid(&remaining, &c, &rows) {
            result.groups.push(part(base, remaining, &[g], None)?);
        } else {
            for id in remaining {
                result.groups.push(part(base, Ids::from([id]), &[g], None)?);
            }
        }
    }
    // A warning is about the two final cards. Check every member of
    // both, even if only one has feedback or a detection-only sibling.
    let mut endpoints = BTreeMap::new();
    for group in &result.groups {
        let family = families.get(&group.id).unwrap_or(&group.members);
        for member in &group.members {
            endpoints.insert(member, family);
        }
    }
    result.uncertain.retain(|a| {
        let (Some(left), Some(right)) = (endpoints.get(&a.left), endpoints.get(&a.right)) else {
            return false;
        };
        !left.contains(&a.right) && !c.conflicts(left, right)
    });
    result.groups.sort_by(|a, b| a.id.cmp(&b.id));
    identity::validate_revision(&result)?;
    Ok(result)
}

pub fn labels(store: &Store, membership: &Membership) -> Result<BTreeMap<String, String>> {
    labels_with(store, membership, report_state(store)?.as_ref())
}
fn labels_with(
    store: &Store,
    membership: &Membership,
    saved: Option<&State>,
) -> Result<BTreeMap<String, String>> {
    let mut names = BTreeMap::new();
    for group in &membership.groups {
        let decisions: Vec<_> = saved
            .iter()
            .flat_map(|s| &s.groups)
            .filter(|g| !g.members.is_disjoint(&group.members))
            .collect();
        let mut explicit: Ids = decisions.iter().filter_map(|g| g.label.clone()).collect();
        if explicit.len() == 1 {
            names.insert(group.id.clone(), explicit.pop_first().unwrap());
        } else if explicit.is_empty()
            && saved.is_none_or(|s| !s.ready)
            && let Some(alias) = store
                .get(&format!("animal_alias:{}", group.id))?
                .filter(|s| !s.trim().is_empty())
        {
            names.insert(group.id.clone(), alias);
        }
    }
    Ok(names)
}

pub(crate) fn display_id(generation: &str, id: &str) -> Result<String> {
    Ok(format!("AU{}", hash(&(generation, id))?))
}

pub(crate) fn displays(store: &Store) -> Result<Vec<DisplayIdentity>> {
    let Some(saved) = state(store)? else {
        return Ok(vec![]);
    };
    let (c, rows) = guards(store, &saved, None)?;
    let mut displays = vec![];
    for group in &saved.groups {
        if group.label.is_none()
            && group
                .members
                .iter()
                .any(|id| saved.choices.hidden.contains_key(id))
        {
            continue;
        }
        if let Some(assertion) = group.identity_link()
            && valid(&group.members, &c, &rows)
        {
            displays.push(DisplayIdentity {
                id: group.id.clone(),
                generation: saved.generation.clone(),
                members: group.members.clone(),
                label: group.label.clone(),
                assertion: assertion.clone(),
            });
        }
    }
    Ok(displays)
}

pub(crate) struct Resolution {
    pub membership: Option<Membership>,
    pub labels: BTreeMap<String, String>,
    pub observations: Ids,
    pub explicit: BTreeMap<String, String>,
    pub display: Vec<DisplayIdentity>,
}
pub(crate) fn resolve(
    store: &Store,
    detections: &BTreeMap<String, Detection>,
    supported: impl FnOnce(&Membership) -> Result<Ids>,
) -> Result<Resolution> {
    let saved = report_state(store)?;
    let model = model_membership(store)?;
    let membership = model
        .map(|m| {
            // Filter *before* attaching a name. Otherwise a model-only
            // bystander can inherit the name after its anchor is removed.
            let physical = supported(&m)?;
            let available = physical
                .iter()
                .filter(|id| detections.contains_key(*id))
                .map(String::as_str)
                .collect();
            bridge_with(
                store,
                &crate::prediction::animal_domain::restrict_membership(&m, &available)?,
                saved.as_ref(),
            )
        })
        .transpose()?;
    let mut explicit = names_by_observation(saved.as_ref());
    explicit.retain(|id, _| detections.contains_key(id));
    let mut names = explicit.clone();
    let mut observations: Ids = explicit.keys().cloned().collect();
    if let Some(m) = &membership {
        names.extend(labels_with(store, m, saved.as_ref())?);
        for g in &m.groups {
            if names.contains_key(&g.id) {
                observations.extend(g.members.iter().cloned());
            }
        }
    }
    let mut display = Vec::new();
    for mut d in displays(store)? {
        d.members.retain(|id| detections.contains_key(id));
        if d.members.is_empty() {
            continue;
        }
        let models: Vec<_> = membership
            .iter()
            .flat_map(|m| &m.groups)
            .filter(|g| !d.members.is_disjoint(&g.members))
            .collect();
        let generation = d
            .generation
            .as_deref()
            .or_else(|| models.first().map(|g| g.generation.as_str()))
            .unwrap_or("participant-animal-display-1");
        let id = display_id(generation, &d.id)?;
        if models
            .iter()
            .any(|g| g.id != id || g.generation != generation)
        {
            continue;
        }
        d.generation = Some(generation.to_owned());
        if let Some(label) = &d.label {
            names.insert(id, label.clone());
        }
        display.push(d);
    }
    Ok(Resolution {
        membership,
        labels: names,
        observations,
        explicit,
        display,
    })
}
