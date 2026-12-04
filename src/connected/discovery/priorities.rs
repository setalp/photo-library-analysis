//! Follow-up questions chosen for the roles and life phases they can clarify.
use super::*;

pub(super) const RELATIONSHIP: &str = "relationship-role";
pub(super) const GROUP: &str = "group-context";
pub(super) const OUTSIDE: &str = "outside-group";
pub(super) const SITE: &str = "site-role";
pub(super) const BEFORE: &str = "before-phase-change";
pub(super) const AFTER: &str = "after-phase-change";
pub(super) const KINDS: &[&str] = &[OUTSIDE, GROUP, RELATIONSHIP, SITE, BEFORE, AFTER];

fn new(kind: &str, sources: Vec<String>, participants: Vec<String>, priority: usize) -> Question {
    Question {
        id: id(kind, (&sources, &participants)),
        kind: kind.into(),
        source_ids: sources,
        occasion: None,
        participants,
        companion_days: None,
        priority,
    }
}

pub(super) fn add(
    store: &Store,
    units: &evidence_units::EvidenceUnits,
    assets: &BTreeMap<&str, &Asset>,
    people: &BTreeMap<String, BTreeSet<String>>,
    observed: &BTreeMap<String, Value>,
    questions: &mut Vec<Question>,
) -> Result<()> {
    let day = |s: &str| {
        assets
            .get(s)
            .filter(|a| !a.date_conflict)
            .and_then(|a| a.capture_day.as_deref())
            .and_then(super::super::date)
    };
    let days = |sources: &[String]| {
        sources
            .iter()
            .filter_map(|s| day(s))
            .collect::<BTreeSet<_>>()
    };
    let owner = scouting::people(store)?
        .into_iter()
        .find(|p| p.owner && p.label.is_some())
        .map(|p| p.id);
    let mut related = BTreeMap::<String, Vec<String>>::new();
    if let Some(owner) = &owner {
        for (source, members) in people.iter().filter(|(_, members)| members.contains(owner)) {
            for other in members.iter().filter(|p| *p != owner) {
                related
                    .entry(other.clone())
                    .or_default()
                    .push(source.clone());
            }
        }
    }
    for (other, sources) in related {
        let dates = days(&sources);
        if dates.len() < 3 {
            continue;
        }
        let spread = (*dates.last().unwrap() - *dates.first().unwrap()).num_days();
        let place_variety = sources
            .iter()
            .filter_map(|s| units.source_units.get(s))
            .filter_map(|u| u.place_id.as_ref())
            .collect::<BTreeSet<_>>()
            .len();
        let priority =
            dates.len().min(30) + place_variety.min(8) * 2 + usize::from(spread >= 180) * 4;
        questions.push(new(
            RELATIONSHIP,
            sources,
            vec![owner.clone().unwrap(), other],
            priority,
        ));
    }
    for period in units.places.iter().flat_map(|p| &p.periods) {
        let sources = &period.source_ids;
        let dates = days(sources);
        if dates.len() < 6 || (*dates.last().unwrap() - *dates.first().unwrap()).num_days() < 60 {
            continue;
        }
        let owner_dates = sources
            .iter()
            .filter(|s| {
                owner
                    .as_ref()
                    .is_some_and(|p| people.get(*s).is_some_and(|x| x.contains(p)))
            })
            .filter_map(|s| day(s))
            .collect::<BTreeSet<_>>();
        let (home_dates, work_dates) = site_dates(sources, assets, observed);
        let signal = home_dates.len() + work_dates.len();
        let priority = dates.len().min(30)
            + owner_dates.len().min(8) * 2
            + usize::from(signal > 0) * 6
            + usize::from(!work_dates.is_empty()) * 8;
        questions.push(new(SITE, sources.clone(), vec![], priority));
    }
    let profile = crate::connected::build_evidence(store)?;
    let mut pairs = BTreeSet::new();
    let away_episodes: BTreeSet<_> = units
        .episodes
        .iter()
        .filter(|e| e.away_candidate)
        .map(|e| e.id.as_str())
        .collect();
    for circle in profile
        .claims
        .iter()
        .filter(|c| c.context["comparison"]["kind"] == "named_group")
        .take(24)
    {
        let members = &circle.subjects;
        let checked_group = circle.context["evidence"][0]["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>();
        let group_days = checked_group
            .iter()
            .filter_map(|s| day(s))
            .collect::<BTreeSet<_>>();
        let group_trips = checked_group
            .iter()
            .filter_map(|s| units.source_units.get(*s))
            .map(|u| u.episode_id.as_str())
            .filter(|id| away_episodes.contains(id))
            .collect::<BTreeSet<_>>();
        let inside: Vec<_> = people
            .iter()
            .filter(|(s, present)| {
                members.iter().all(|p| present.contains(p))
                    && day(s).is_some_and(|d| !group_days.contains(&d))
            })
            .map(|(s, _)| s.clone())
            .collect();
        let priority = group_days.len().min(15) + 10;
        if !inside.is_empty() {
            questions.push(new(GROUP, inside, members.clone(), priority));
        }
        for (i, left) in members.iter().enumerate() {
            for right in &members[i + 1..] {
                let pair = vec![left.clone(), right.clone()];
                if !pairs.insert(pair.clone()) {
                    continue;
                }
                let outside = people
                    .iter()
                    .filter(|(s, present)| {
                        present.contains(left)
                            && present.contains(right)
                            && members.iter().filter(|p| present.contains(*p)).count() == 2
                            && day(s).is_some_and(|d| !group_days.contains(&d))
                            && units
                                .source_units
                                .get(*s)
                                .is_none_or(|u| !group_trips.contains(u.episode_id.as_str()))
                    })
                    .map(|(s, _)| s.clone())
                    .collect::<Vec<_>>();
                if !outside.is_empty() {
                    questions.push(new(
                        OUTSIDE,
                        outside,
                        pair,
                        priority
                            + usize::from(owner.as_ref().is_some_and(|p| p == left || p == right))
                                * 3,
                    ));
                }
            }
        }
    }
    let mut phases: Vec<_> = profile
        .claims
        .iter()
        .filter(|c| c.context["comparison"]["kind"] == "life_phase")
        .filter_map(|c| {
            let phase = &c.context["comparison"];
            let first = super::super::date(phase["first"].as_str()?)?;
            let last = super::super::date(phase["last"].as_str()?)?;
            let area_sources = super::super::questions::phase_area_sources(c)?;
            Some((first, last, area_sources))
        })
        .collect();
    // Use sustained base periods as boundaries even when scene coverage is
    // still too sparse to explain them in the dossier.
    if phases.len() < 2 {
        phases = profile
            .claims
            .iter()
            .filter(|c| c.predicate == "base_area_candidate")
            .filter_map(|c| {
                let first = super::super::date(c.context["first"].as_str()?)?;
                let last = super::super::date(c.context["last"].as_str()?)?;
                ((last - first).num_days() >= 84).then_some((first, last, c.source_ids.clone()))
            })
            .collect();
    }
    phases.sort_by_key(|p| (p.0, p.1));
    for (left, right) in phases.iter().zip(phases.iter().skip(1)) {
        let gap = (right.0 - left.1).num_days();
        if !(-183..=730).contains(&gap) {
            continue;
        }
        let priority = dates_near(left.1, &left.2, &day).len().min(15)
            + dates_near(right.0, &right.2, &day).len().min(15);
        for (kind, anchor, sources) in [(BEFORE, left.1, &left.2), (AFTER, right.0, &right.2)] {
            let candidates: Vec<_> = sources
                .iter()
                .filter(|s| day(s).is_some_and(|d| (d - anchor).num_days().abs() <= 90))
                .cloned()
                .collect();
            if days(&candidates).len() >= 2 {
                questions.push(new(kind, candidates, vec![], priority));
            }
        }
    }
    Ok(())
}

fn dates_near(
    anchor: NaiveDate,
    sources: &[String],
    day: &impl Fn(&str) -> Option<NaiveDate>,
) -> BTreeSet<NaiveDate> {
    sources
        .iter()
        .filter_map(|s| day(s))
        .filter(|d| (*d - anchor).num_days().abs() <= 90)
        .collect()
}

fn site_dates<'a>(
    sources: &[String],
    assets: &BTreeMap<&str, &'a Asset>,
    observed: &BTreeMap<String, Value>,
) -> (BTreeSet<&'a str>, BTreeSet<&'a str>) {
    let mut home = BTreeSet::new();
    let mut work = BTreeSet::new();
    for s in sources {
        let Some(day) = assets
            .get(s.as_str())
            .filter(|a| !a.date_conflict)
            .and_then(|a| a.capture_day.as_deref())
        else {
            continue;
        };
        let Some(g) = observed
            .get(s)
            .and_then(|v| serde_json::from_value::<grounding::Grounded>(v.clone()).ok())
        else {
            continue;
        };
        let signals = crate::context_observation::signals(&g);
        if signals.get("home") == Some(&2) {
            home.insert(day);
        }
        if signals.get("work") == Some(&2) {
            work.insert(day);
        }
    }
    (home, work)
}

pub(super) fn settled(
    q: &Question,
    assets: &BTreeMap<&str, &Asset>,
    observed: &BTreeMap<String, Value>,
) -> Option<bool> {
    if q.kind == SITE {
        let (home, work) = site_dates(&q.source_ids, assets, observed);
        let (lead, other) = (home.len().max(work.len()), home.len().min(work.len()));
        return Some(lead >= 4 && lead >= other + 3);
    }
    // A promising photo is a reason to investigate a pair. Establishing
    // the actual relationship uses the separate dossier evidence rules.
    if matches!(q.kind.as_str(), RELATIONSHIP | OUTSIDE) {
        return Some(false);
    }
    if q.kind == GROUP {
        let dates: BTreeSet<_> = q
            .source_ids
            .iter()
            .filter(|s| observed.get(*s).is_some_and(useful))
            .filter_map(|s| {
                assets
                    .get(s.as_str())
                    .filter(|a| !a.date_conflict)?
                    .capture_day
                    .as_deref()
            })
            .collect();
        return Some(dates.len() >= 2);
    }
    if matches!(q.kind.as_str(), BEFORE | AFTER) {
        let dates: BTreeSet<_> = q
            .source_ids
            .iter()
            .filter(|s| observed.get(*s).is_some_and(useful))
            .filter_map(|s| {
                assets
                    .get(s.as_str())
                    .filter(|a| !a.date_conflict)?
                    .capture_day
                    .as_deref()
            })
            .collect();
        return Some(dates.len() >= 3);
    }
    None
}

/// A retrieval cue only. A text hit never establishes identity or a relationship.
pub(super) fn relationship_cue(text: &str) -> bool {
    let t = format!(
        " {} ",
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    );
    [
        " my mother ",
        " my father ",
        " my mom ",
        " my dad ",
        " my partner ",
        " my sister ",
        " my brother ",
        " my cousin ",
        " my spouse ",
        " my wife ",
        " my husband ",
        " anniversary ",
        " wedding ",
        " engagement ",
        " family reunion ",
        " class reunion ",
        " colleague ",
        " coworker ",
        " team dinner ",
        " class of ",
    ]
    .iter()
    .any(|cue| t.contains(cue))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relationship_search_cues_do_not_settle_a_role() {
        assert!(relationship_cue("My sister, Morgan"));
        assert!(relationship_cue("University class of 2017"));
        assert!(!relationship_cue("People walking around outdoors"));
        let question = new(
            RELATIONSHIP,
            vec!["one".into()],
            vec!["a".into(), "b".into()],
            4,
        );
        let scene = json!({"observation":{"medium":"photograph","layout":"single_scene",
            "person_observations":[{"with_face_id":"F2","action":"attending a wedding"}]}});
        assert_eq!(
            settled(
                &question,
                &BTreeMap::new(),
                &BTreeMap::from([("one".into(), scene)])
            ),
            Some(false)
        );
    }
}
