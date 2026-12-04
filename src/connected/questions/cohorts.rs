//! Dated scenes and recurring named groups. Each group begins with people
//! verified in the same frame; a triangle of pairwise links is insufficient.
use super::*;

#[derive(Default)]
pub(super) struct Occasions {
    destinations: BTreeMap<String, String>,
    venues: BTreeMap<String, String>,
    associated: BTreeMap<String, String>,
}

impl Occasions {
    pub(super) fn build(claims: &[&Claim]) -> Self {
        let mut index = Self::default();
        for c in claims {
            if c.predicate == "trip_candidate" {
                for source in strings(&c.context["destination_source_ids"]) {
                    index
                        .destinations
                        .entry(source)
                        .or_insert_with(|| c.id.clone());
                }
            }
            if c.predicate == "trip_candidate" {
                for source in strings(&c.context["associated_source_ids"]) {
                    index
                        .associated
                        .entry(source)
                        .and_modify(|prior| {
                            if *prior != c.id {
                                prior.clear();
                            }
                        })
                        .or_insert_with(|| c.id.clone());
                }
            }
            if c.predicate == "venue_period"
                && let Some(site) = c.context["place_id"].as_str()
            {
                for source in &c.source_ids {
                    index
                        .venues
                        .entry(source.clone())
                        .or_insert_with(|| site.to_owned());
                }
            }
        }
        index
    }

    fn positioned(&self, s: &str) -> bool {
        self.venues.contains_key(s) || self.destinations.contains_key(s)
    }

    fn key(&self, ix: &Index, source: &str) -> String {
        if let Some(trip) = self
            .destinations
            .get(source)
            .or_else(|| self.associated.get(source).filter(|id| !id.is_empty()))
        {
            return trip.clone();
        }
        let day = ix.dates[source];
        self.venues
            .get(source)
            .map_or_else(|| day.to_string(), |site| format!("{day}/{site}"))
    }

    pub(super) fn count(&self, ix: &Index, sources: &Sources) -> usize {
        sources
            .iter()
            .map(|s| self.key(ix, s))
            .collect::<BTreeSet<_>>()
            .len()
    }
}

pub(super) struct Cohort {
    pub(super) members: Sources,
    pub(super) frames: Sources,
    pub(super) title: String,
    pub(super) role: &'static str,
    pub(super) contexts: BTreeMap<&'static str, Sources>,
    pub(super) occasions: usize,
}

pub(super) struct Comparison<'a> {
    pub(super) group: &'a Cohort,
    pub(super) within: Sources,
    pub(super) outside: Sources,
    pub(super) within_occasions: usize,
    pub(super) outside_occasions: usize,
}

pub(super) fn build(ix: &Index, occasions: &Occasions, claims: &[&Claim]) -> Vec<Cohort> {
    let mut candidates = BTreeMap::<Sources, Sources>::new();
    for (source, people) in &ix.faces {
        if !(3..=8).contains(&people.len())
            || !ix.dates.contains_key(source)
            || !ix.ordinary(source)
        {
            continue;
        }
        let members: Vec<_> = people.iter().collect();
        for mask in 0..(1u32 << members.len()) {
            if !(3..=5).contains(&mask.count_ones()) {
                continue;
            }
            let key = members
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, id)| (*id).clone())
                .collect();
            candidates.entry(key).or_default().insert(source.clone());
        }
    }
    let mut groups = Vec::new();
    for (members, frames) in candidates {
        let frames = ix.independent(frames);
        let n = occasions.count(ix, &frames);
        if n < 2 || ix.days(&frames).len() < 2 {
            continue;
        }
        let contexts: BTreeMap<_, _> = ["home", "work", "study", "social"]
            .into_iter()
            .map(|tag| {
                (
                    tag,
                    frames
                        .iter()
                        .filter(|s| ix.clear(s, tag))
                        .cloned()
                        .collect(),
                )
            })
            .collect();
        let support = |tag| occasions.count(ix, &contexts[tag]);
        let family_anchor = claims.iter().any(|c| {
            c.status == "participant-confirmed"
                && c.subjects.len() == 2
                && c.subjects.iter().all(|id| members.contains(id))
                && matches!(
                    c.context["participant_role"]["role"].as_str(),
                    Some("partner" | "spouse" | "parent" | "child" | "sibling" | "extended_family")
                )
        });
        let role = match (
            support("work"),
            support("study"),
            support("home"),
            support("social"),
        ) {
            (work, study, _, _) if work >= 2 && work > study => "Possible work circle",
            (work, study, _, _) if study >= 2 && study > work => {
                "Possible school or college circle"
            }
            (_, _, home, _) if home >= 2 && family_anchor => "Possible family circle",
            (_, _, home, _) if home >= 2 => "Recurring residential circle",
            (_, _, _, social) if social >= 2 => "Recurring social circle",
            _ => "Recurring circle",
        };
        let names = members
            .iter()
            .map(|m| ix.names[m].as_str())
            .collect::<Vec<_>>()
            .join(", ");
        groups.push(Cohort {
            members,
            frames,
            title: names,
            role,
            contexts,
            occasions: n,
        });
    }
    groups.sort_by_key(|g| {
        (
            std::cmp::Reverse(g.occasions),
            std::cmp::Reverse(g.members.len()),
            g.members.clone(),
        )
    });
    let mut distinctive: Vec<Cohort> = Vec::new();
    let mut support_index = BTreeMap::<Sources, Vec<usize>>::new();
    for group in groups {
        let same_frames = support_index.entry(group.frames.clone()).or_default();
        if same_frames
            .iter()
            .any(|&i| group.members.is_subset(&distinctive[i].members))
        {
            continue;
        }
        same_frames.push(distinctive.len());
        distinctive.push(group);
    }

    distinctive
}

pub(super) fn compare<'a>(
    ix: &Index,
    occasions: &Occasions,
    groups: &'a [Cohort],
    a: &str,
    b: &str,
    shared: &Sources,
) -> Option<Comparison<'a>> {
    let group = groups
        .iter()
        .find(|g| g.members.contains(a) && g.members.contains(b))?;
    let group_keys: BTreeSet<_> = group.frames.iter().map(|s| occasions.key(ix, s)).collect();
    let group_days = ix.days(&group.frames);
    let undifferentiated = group
        .frames
        .iter()
        .filter(|s| !occasions.positioned(s))
        .map(|s| ix.dates[s])
        .collect::<Dates>();
    let (within, outside): (Sources, Sources) = shared.iter().cloned().partition(|s| {
        let date = &ix.dates[s];
        group_keys.contains(&occasions.key(ix, s))
            || undifferentiated.contains(date)
            || (!occasions.positioned(s) && group_days.contains(date))
    });
    let verified_within = within
        .iter()
        .map(|s| occasions.key(ix, s))
        .filter(|key| group_keys.contains(key))
        .collect::<BTreeSet<_>>()
        .len();
    Some(Comparison {
        group,
        within_occasions: verified_within,
        outside_occasions: occasions.count(ix, &outside),
        within,
        outside,
    })
}

pub(super) fn add(ix: &Index, index: &Occasions, groups: &[Cohort], out: &mut Vec<Claim>) {
    for g in groups {
        let days = ix.days(&g.frames);
        let first = days.first().unwrap();
        let last = days.last().unwrap();
        let mut rows = vec![ix.sentence(
            format!("These named people are together in the same checked scenes on {} across {}, from {first} to {last}.",
                counted(days.len(), "capture date"), counted(g.occasions, "occasion")), &g.frames,
        )];
        let roles = [
            ("home", "Residential"),
            ("work", "Workplace"),
            ("study", "Education"),
            ("social", "Social"),
        ];
        for (tag, label) in roles {
            let verified = &g.contexts[tag];
            if !verified.is_empty() {
                rows.push(ix.comparison(
                    format!(
                        "{label} scenes show this group on {}.",
                        counted(index.count(ix, verified), "occasion")
                    ),
                    &g.frames,
                    verified,
                ));
            }
        }
        let destinations: Sources = g
            .frames
            .iter()
            .filter(|s| index.destinations.contains_key(*s))
            .cloned()
            .collect();
        if !destinations.is_empty() {
            rows.push(ix.comparison(
                format!(
                    "The group is pictured together at destinations on {}.",
                    counted(index.count(ix, &destinations), "visit")
                ),
                &g.frames,
                &destinations,
            ));
        }
        let venues: BTreeSet<_> = g
            .frames
            .iter()
            .filter_map(|s| index.venues.get(s))
            .collect();
        if venues.len() >= 2 {
            rows.push(ix.sentence(
                format!(
                    "The group is checked at {}.",
                    counted(venues.len(), "distinct 250 m site")
                ),
                &g.frames,
            ));
        }
        let mut interactions = BTreeMap::<(String, String, String), Sources>::new();
        for source in &g.frames {
            for r in ix.scenes[source]
                .observation
                .person_observations
                .iter()
                .flatten()
            {
                let Some(a) = ix.face_person.get(&r.face_id) else {
                    continue;
                };
                let Some(b) = r
                    .with_face_id
                    .as_ref()
                    .and_then(|face| ix.face_person.get(face))
                else {
                    continue;
                };
                let action = r.interaction.trim().to_lowercase();
                if a != b
                    && g.members.contains(a)
                    && g.members.contains(b)
                    && !action.is_empty()
                    && action.len() <= 85
                    && !action.chars().any(|c| c.is_ascii_digit() || c == '@')
                    && [
                        "helping",
                        "handing",
                        "hugging",
                        "walking with",
                        "working with",
                        "playing",
                        "serving",
                        "sharing",
                        "standing arm in arm",
                    ]
                    .iter()
                    .any(|p| action.starts_with(p))
                {
                    interactions
                        .entry((a.clone(), b.clone(), action))
                        .or_default()
                        .insert(source.clone());
                }
            }
        }
        if let Some(((a, b, action), sources)) = interactions
            .into_iter()
            .filter(|(_, ids)| index.count(ix, ids) >= 2)
            .max_by_key(|(_, ids)| index.count(ix, ids))
        {
            rows.push(ix.sentence(format!("Saved scene descriptions repeatedly link {} and {} through this visible interaction (“{action}”).", ix.names[&a], ix.names[&b]), &sources));
        }
        let mut c = question(ComparisonSection::Groups, "relationships", g.members.iter().cloned().collect(),
            format!("{} · {}", g.title, g.role),
            "This group recurs in shared scenes. Its dated settings help explain which individual connections are specific to the circle.".into(),
            "A group can include relatives, friends, colleagues and guests. Its setting leaves individual roles open.",
            72 + g.occasions.min(12) * 2 + usize::from(g.role != "Recurring circle") * 8, rows);
        c.context["comparison"] = json!({"kind":"named_group","group_role":g.role,"occasions":g.occasions,
            "capture_days":days.len(),"first":first.to_string(),"last":last.to_string(),
            "confidence":if g.occasions >= 3 {"moderate"} else {"low"}});
        out.push(c);
    }
}
