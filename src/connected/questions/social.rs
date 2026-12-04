use super::*;
use chrono::Datelike;

fn scope(c: &Claim) -> Sources {
    if c.predicate == "trip_candidate" {
        strings(&c.context["destination_source_ids"])
    } else {
        c.source_ids.iter().cloned().collect()
    }
}
fn overlap(a: &Sources, b: &Sources) -> Sources {
    a.intersection(b).cloned().collect()
}
pub(super) fn named_at(ix: &Index, src: &Sources) -> Vec<(String, usize)> {
    let mut people = BTreeMap::<String, Dates>::new();
    for s in src {
        if let Some(d) = ix.dates.get(s) {
            for id in ix.faces.get(s).into_iter().flatten() {
                people.entry(id.clone()).or_default().insert(*d);
            }
        }
    }
    let mut ranked: Vec<_> = people.into_iter().map(|(k, v)| (k, v.len())).collect();
    ranked.sort_by_key(|(k, n)| (std::cmp::Reverse(*n), k.clone()));
    ranked
}
fn names(ix: &Index, p: &[(String, usize)]) -> String {
    p.iter()
        .take(4)
        .map(|(id, _)| ix.names[id].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
struct Setting<'a> {
    card: &'a Claim,
    ids: Sources,
    signals: BTreeMap<String, Sources>,
}
fn source_tags(ix: &Index, ids: &Sources) -> BTreeMap<String, Sources> {
    let mut tags = BTreeMap::<String, Sources>::new();
    for s in ids {
        if let Some(g) = ix.scenes.get(s) {
            for (tag, _) in crate::context_observation::signals(g) {
                tags.entry(tag).or_default().insert(s.clone());
            }
        }
    }
    tags
}
fn tagged(ix: &Index, places: &[Setting], shared: &Sources, tag: &str) -> Sources {
    // Venue use must survive removal of every co-frame of the pair being assessed.
    let mut supported = Sources::new();
    for v in places {
        let Some(raw) = v.signals.get(tag) else {
            continue;
        };
        let outside: Sources = raw
            .difference(shared)
            .filter(|s| ix.clear(s, tag))
            .cloned()
            .collect();
        let meetings = overlap(&v.ids, shared);
        let days = ix.days(&meetings);
        let outside_dates = ix.days(&outside);
        if days.len() >= 2 && outside_dates.difference(&days).next().is_some() {
            supported.extend(meetings);
            supported.extend(outside);
        }
    }
    supported
}
/// Intersect the actual source memberships. A regional label or an overlapping
/// date alone cannot put someone at a venue.
fn visit_activity(
    ix: &Index,
    trips: &[&Setting],
    locations: &BTreeMap<&str, (&str, &str)>,
) -> Vec<EvidenceRow> {
    // The unit of recurrence is a named person at one fine venue on separate
    // visits. A repeated action must belong to that person's own face record.
    let mut visits = BTreeMap::<(&str, &str, &String), BTreeMap<&str, Sources>>::new();
    for t in trips {
        for id in &t.ids {
            let (Some(people), Some(&(place, label))) =
                (ix.faces.get(id), locations.get(id.as_str()))
            else {
                continue;
            };
            for p in people {
                visits
                    .entry((place, label, p))
                    .or_default()
                    .entry(&t.card.id)
                    .or_default()
                    .insert(id.clone());
            }
        }
    }
    let mut ranked = Vec::new();
    for ((_, label, p), episodes) in visits {
        if episodes.len() < 2 {
            continue;
        }
        let ids: Sources = episodes.values().flatten().cloned().collect();
        let days = ix.days(&ids);
        if days.len() < 2 {
            continue;
        }
        let mut actions = BTreeMap::<String, BTreeMap<&str, Sources>>::new();
        for (episode, photos) in &episodes {
            for id in photos {
                for actor in ix.scenes[id]
                    .observation
                    .person_observations
                    .iter()
                    .flatten()
                {
                    if ix.face_person.get(&actor.face_id) == Some(p)
                        && let Some(action) = super::topics::topic(&actor.action, false)
                    {
                        actions
                            .entry(action)
                            .or_default()
                            .entry(episode)
                            .or_default()
                            .insert(id.clone());
                    }
                }
            }
        }
        let verb = actions
            .into_iter()
            .filter_map(|(action, by_episode)| {
                let n = by_episode.len();
                let src: Sources = by_episode.into_values().flatten().collect();
                (n >= 2 && ix.days(&src).len() >= 2).then_some((n, action, src))
            })
            .max_by_key(|(n, _, src)| (*n, ix.days(src).len()));
        let who = &ix.names[p];
        let mut rows = Vec::new();
        if let Some((n, action, src)) = verb {
            rows.push(ix.sentence(format!("At {label}, {who} is described as {action} in {n} separate destination periods."), &src));
        }
        rows.push(ix.sentence(format!("{who} is pictured at {label} in {} destination periods, including {} and {}. The purpose of the visits remains open.",episodes.len(),days.first().unwrap(),days.last().unwrap()),&ids));
        // Give the reader a literal observation from early and late visits. No
        // list of interesting objects decides which venues or people qualify.
        let mut dated: Vec<_> = episodes
            .values()
            .filter_map(|photos| {
                photos
                    .iter()
                    .filter_map(|id| {
                        let obs = &ix.scenes[id].observation;
                        let excerpt = obs
                            .visible
                            .iter()
                            .find(|v| v.face_id.is_none() && !v.detail.trim().is_empty())?;
                        Some((ix.dates[id], id, excerpt.detail.as_str()))
                    })
                    .min()
            })
            .collect();
        dated.sort();
        if let Some((first, last)) = dated.first().zip(dated.last()) {
            for example in [first, last].into_iter().collect::<BTreeSet<_>>() {
                let (day, id, detail) = *example;
                rows.push(ix.sentence(
                    format!("At {label} on {day}, the saved description records “{detail}”."),
                    &[id.clone()].into(),
                ));
            }
        }
        ranked.push((
            std::cmp::Reverse(episodes.len()),
            std::cmp::Reverse(days.len()),
            label,
            p,
            rows,
        ));
    }
    ranked.sort_by(|a, b| (&a.0, &a.1, a.2, a.3).cmp(&(&b.0, &b.1, b.2, b.3)));
    ranked
        .into_iter()
        .take(2)
        .flat_map(|(_, _, _, _, rows)| rows)
        .collect()
}

fn pair_activity(
    ix: &Index,
    shared: &Sources,
    a: &str,
    b: &str,
    claims: &[&Claim],
    frequency: &BTreeMap<String, usize>,
) -> Option<EvidenceRow> {
    let mut best = None;
    let mut best_rank = None;
    let stated = |s: &str| {
        !s.trim().is_empty()
            && !matches!(
                s.trim().to_lowercase().as_str(),
                "none" | "unknown" | "unclear" | "unspecified" | "n/a"
            )
            && !s.trim().to_lowercase().starts_with("no ")
    };
    for source in shared {
        let Some(rows) = &ix.scenes[source].observation.person_observations else {
            continue;
        };
        for r in rows {
            let Some(who) = ix.face_person.get(&r.face_id) else {
                continue;
            };
            let other = if who == a {
                b
            } else if who == b {
                a
            } else {
                continue;
            };
            let target = r.with_face_id.as_ref().and_then(|f| ix.face_person.get(f));
            if r.with_face_id.is_some() && target.map(String::as_str) != Some(other) {
                continue;
            }
            let interaction = r.interaction.trim();
            let counterpart = rows
                .iter()
                .find(|v| ix.face_person.get(&v.face_id).is_some_and(|p| p == other));
            let second = counterpart
                .filter(|v| {
                    v.with_face_id
                        .as_ref()
                        .is_none_or(|f| ix.face_person.get(f) == Some(who))
                })
                .map(|v| v.interaction.trim())
                .filter(|s| stated(s));
            let linked = target.is_some();
            if !stated(interaction) || (!linked && second.is_none()) {
                continue;
            }
            // Once attribution is equal, prefer descriptions that distinguish
            // these actors' roles and are less common in this workspace.
            let count = |phrase: &str| {
                frequency
                    .get(&phrase.trim().to_lowercase())
                    .copied()
                    .unwrap_or(0)
            };
            let rank = (
                linked,
                second.is_some(),
                ix.faces[source].len() == 2,
                second.is_some_and(|s| !s.eq_ignore_ascii_case(interaction)),
                std::cmp::Reverse(count(interaction).max(second.map_or(0, count))),
                std::cmp::Reverse(ix.dates[source]),
            );
            if best_rank.is_none_or(|old| rank > old) {
                best_rank = Some(rank);
                best = Some((source, who, other, interaction, second));
            }
        }
    }
    let (source, who, other, interaction, second) = best?;
    let place = claims
        .iter()
        .find(|c| c.predicate == "observed_area" && c.source_ids.contains(source))
        .map(|c| format!(" near {}", c.title.trim_start_matches("Near ")))
        .unwrap_or_default();
    let line = if let Some(second) = second {
        format!(
            "On {}{place}, {} is described as “{interaction}” and {} as “{second}” in the same photograph.",
            ix.dates[source], ix.names[who], ix.names[other]
        )
    } else {
        format!(
            "On {}{place}, {} is described as “{interaction}” in a photograph with {}.",
            ix.dates[source], ix.names[who], ix.names[other]
        )
    };
    Some(ix.sentence(line, &[source.clone()].into()))
}
fn caption_role(ix: &Index, sources: &Sources, other: &str) -> Option<(&'static str, EvidenceRow)> {
    let name = ix.names.get(other)?;
    let normalize = |text: &str| {
        text.split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let full_name = normalize(name);
    if full_name.split_whitespace().count() < 2 {
        return None;
    }
    let roles = [
        (
            "Possible parent",
            &["mother", "father", "mom", "mum", "dad"][..],
        ),
        ("Possible sibling", &["sister", "brother", "sibling"][..]),
        (
            "Possible partner",
            &["partner", "boyfriend", "girlfriend"][..],
        ),
        ("Possible spouse", &["spouse", "husband", "wife"][..]),
        (
            "Possible extended family",
            &[
                "cousin",
                "aunt",
                "uncle",
                "grandmother",
                "grandfather",
                "niece",
                "nephew",
            ][..],
        ),
        ("Possible friend", &["friend", "best friend"][..]),
    ];
    let mut matches = BTreeMap::<_, (Sources, &str)>::new();
    for source in sources {
        for caption in ix.named_captions.get(source).into_iter().flatten() {
            let text = format!(" {} ", normalize(caption));
            for (label, terms) in roles {
                if let Some(term) = terms.iter().copied().find(|term| {
                    text.contains(&format!(" my {term} {full_name} "))
                        || text.contains(&format!(" {full_name} my {term} "))
                }) {
                    matches
                        .entry(label)
                        .or_insert_with(|| (Sources::new(), term))
                        .0
                        .insert(source.clone());
                }
            }
        }
    }
    if matches.len() != 1 {
        return None;
    }
    let (label, (ids, term)) = matches.into_iter().next()?;
    Some((label, ix.sentence(
        format!("A saved caption describes {name} as “my {term}.” Both people appear in the same checked scene."), &ids
    )))
}

pub(super) fn add(
    ix: &Index,
    claims: &[&Claim],
    occasions: &cohorts::Occasions,
    circles: &[cohorts::Cohort],
    out: &mut Vec<Claim>,
) {
    let mut bases = Vec::new();
    let mut venues = Vec::new();
    let mut trips = Vec::new();
    for &c in claims {
        let target = match c.predicate.as_str() {
            "base_area_candidate" => &mut bases,
            "venue_period" => &mut venues,
            "trip_candidate" => &mut trips,
            _ => continue,
        };
        let ids = ix.independent(scope(c));
        let signals = source_tags(ix, &ids);
        target.push(Setting {
            card: c,
            ids,
            signals,
        });
    }
    let mut together: BTreeMap<(String, String), Sources> = BTreeMap::new();
    for (source, people) in &ix.faces {
        let p: Vec<_> = people.iter().collect();
        for (i, &a) in p.iter().enumerate() {
            for &b in &p[i + 1..] {
                together
                    .entry((a.clone(), b.clone()))
                    .or_default()
                    .insert(source.clone());
            }
        }
    }
    let counts: BTreeMap<_, _> = together
        .iter()
        .map(|(k, v)| (k.clone(), ix.days(&ix.independent(v.clone())).len()))
        .collect();
    let owner_pairs: BTreeMap<_, _> = together
        .iter()
        .filter_map(|((a, b), ids)| {
            let owner = ix.owner.as_ref()?;
            let other = if a == owner {
                b
            } else if b == owner {
                a
            } else {
                return None;
            };
            Some((other.clone(), ix.independent(ids.clone())))
        })
        .collect();
    let mut frequency = BTreeMap::<String, usize>::new();
    for (id, scene) in &ix.scenes {
        if !ix.ordinary(id) {
            continue;
        }
        let phrases: BTreeSet<_> = scene
            .observation
            .person_observations
            .iter()
            .flatten()
            .filter(|r| ix.face_person.contains_key(&r.face_id))
            .map(|r| r.interaction.trim().to_lowercase())
            .collect();
        for phrase in phrases {
            *frequency.entry(phrase).or_default() += 1;
        }
    }
    for ((a, b), ids) in together {
        let shared = ix.independent(ids);
        let days = ix.days(&shared);
        if days.len() < 2 {
            continue;
        }
        // Explicit statements and corrections for this pair take priority over guesses.
        if ix
            .reviewed_pairs
            .contains(&[a.clone(), b.clone()].into_iter().collect())
        {
            continue;
        }
        let joined = |sets: &[Setting]| {
            let mut places = BTreeSet::new();
            let mut src = Sources::new();
            let mut episodes = 0;
            for v in sets {
                let hit = overlap(&v.ids, &shared);
                if !hit.is_empty() {
                    episodes += 1;
                    places.insert(v.card.context["place_id"].as_str().unwrap_or("").to_owned());
                    src.extend(hit);
                }
            }
            (places.len(), episodes, src)
        };
        let (nb, _, base_src) = joined(&bases);
        let (nt, ne, trip_src) = joined(&trips);
        let mut contextual = Vec::new();
        let mut work = Sources::new();
        let mut school = Sources::new();
        for (tag, dst) in [("work", &mut work), ("study", &mut school)] {
            let direct: Sources = shared
                .iter()
                .filter(|s| ix.clear(s, tag))
                .cloned()
                .collect();
            if ix.days(&direct).len() >= 2 {
                dst.extend(direct);
            }
            dst.extend(tagged(ix, &venues, &shared, tag));
        }
        let social: Sources = shared
            .iter()
            .filter(|s| ix.clear(s, "social"))
            .cloned()
            .collect();
        let home: Sources = shared
            .iter()
            .filter(|s| ix.clear(s, "home"))
            .cloned()
            .collect();
        let focused: Sources = shared
            .iter()
            .filter(|s| ix.ordinary(s) && ix.detected_faces.get(*s) == Some(&2))
            .cloned()
            .collect();
        let grouped: Sources = shared
            .iter()
            .filter(|s| ix.ordinary(s) && ix.detected_faces.get(*s).is_some_and(|n| *n > 2))
            .cloned()
            .collect();
        let anniversaries: Sources = focused
            .iter()
            .filter(|s| {
                let g = &ix.scenes[*s];
                g.observation.person_observations.iter().flatten().any(|r| {
                    let l = ix.face_person.get(&r.face_id);
                    let other = r.with_face_id.as_ref().and_then(|f| ix.face_person.get(f));
                    let text = format!("{} {}", r.action, r.interaction).to_lowercase();
                    l.zip(other)
                        .is_some_and(|(x, y)| (x == &a && y == &b) || (x == &b && y == &a))
                        && ["their anniversary", "our anniversary", "their wedding"]
                            .iter()
                            .any(|q| text.contains(q))
                        && !text.contains("possibly")
                })
            })
            .cloned()
            .collect();
        let yrs: BTreeSet<_> = days.iter().map(|d| d.year()).collect();
        let cross = yrs.len() >= 2 && nb > 0 && (nt >= 2 || nb >= 2 && nt >= 1);
        let directed=claims.iter().find_map(|c| {
            if c.context["kind"]!="document_relationship" || c.status=="unresolved" || c.fact_ids.is_empty()
                || c.source_ids.iter().any(|s|ix.restricted.contains(s)){return None;}
            let subject=c.context["subject_candidates"].as_array()?;
            let object=c.context["object_candidates"].as_array()?;
            if subject.len()!=1||object.len()!=1{return None;}
            let (x,y)=(subject[0].as_str()?,object[0].as_str()?);
            if !((x==a && y==b)||(x==b && y==a))||!c.subjects.iter().any(|id|id==x){return None;}
            let role=match c.context["statement"]["role"].as_str()?{
                "parent_of"=>("Possible parent and child","parent of"),"child_of"=>("Possible parent and child","child of"),
                "partner_of"=>("Possible partners","partner of"),"spouse_of"=>("Possible spouses","spouse of"),
                "sibling_of"=>("Possible siblings","sibling of"),"extended_family_of"=>("Possible extended family","relative of"),_=>return None};
            Some((role.0,ix.sentence(format!("A document linked to {} identifies its subject as {} {}. The second name is a candidate match to the reviewed person.",ix.names[x],role.1,ix.names[y]),&c.source_ids.iter().cloned().collect())))
        });
        let owner = ix.owner.as_ref().is_some_and(|o| o == &a || o == &b);
        let focal = if ix.owner.as_ref() == Some(&b) {
            &b
        } else {
            &a
        };
        let mut nearest_alternative = 0;
        let mut stronger = 0;
        for ((x, y), &n) in &counts {
            if (x == focal || y == focal) && !(x == &a && y == &b) {
                nearest_alternative = nearest_alternative.max(n);
                stronger += usize::from(n > days.len());
            }
        }
        let residential_days = ix.days(&home);
        let duo_days = ix.days(&focused);
        let caption = owner
            .then(|| caption_role(ix, &shared, if focal == &a { &b } else { &a }))
            .flatten();
        let circle = cohorts::compare(ix, occasions, circles, &a, &b, &shared);
        let outside_pair: Sources = circle.as_ref().map_or_else(
            || focused.clone(),
            |scope| overlap(&focused, &scope.outside),
        );
        let partner_pattern = owner
            && cross
            && days.len() >= 8
            && days.len() >= nearest_alternative + 2
            && duo_days.len() >= 4
            && occasions.count(ix, &outside_pair) >= 2
            && residential_days.len() >= 2
            && ix.days(&trip_src).difference(&residential_days).count() >= 2;
        let (role, alternative) = if let Some((role, line)) = directed {
            contextual.push(line);
            (
                role,
                "The second named document subject could be a different person with the same name.",
            )
        } else if let Some((role, line)) = caption {
            contextual.push(line);
            (
                role,
                "The relationship is stated from the caption writer’s viewpoint. The owner is a plausible match to the writer because both people are pictured.",
            )
        } else if !anniversaries.is_empty()
            && ix.days(&home).difference(&ix.days(&anniversaries)).count() >= 2
        {
            contextual.push(ix.sentence("A pair-linked ceremony or anniversary cue and domestic scenes on separate dates favor a partner interpretation.".into(),&home.union(&anniversaries).cloned().collect()));
            (
                "Possible partners",
                "Their roles in the celebration could be misidentified. A close family or friendship connection remains possible.",
            )
        } else if !work.is_empty() && !school.is_empty() {
            (
                "Work and education connection",
                "The pair may have met through different institutions at different times.",
            )
        } else if !school.is_empty() {
            if ix
                .days(&social)
                .difference(&ix.days(&school))
                .next()
                .is_some()
            {
                (
                    "Likely school or college friends",
                    "They might be colleagues at an institution who also socialize.",
                )
            } else {
                (
                    "Likely education peers",
                    "Teaching, visiting and family attendance can also bring people to an educational venue.",
                )
            }
        } else if !work.is_empty() {
            if ix
                .days(&social)
                .difference(&ix.days(&work))
                .next()
                .is_some()
            {
                (
                    "Likely colleagues who also socialize",
                    "Friends may visit the same workplace or attend professional events.",
                )
            } else {
                (
                    "Likely colleagues",
                    "A client, visitor or friend at professional events could fit the pattern.",
                )
            }
        } else if partner_pattern {
            contextual.push(ix.sentence(
                "Residential scenes and shared destination photos occur on separate dates. Repeated photos with exactly two detected faces make partner a useful hypothesis to test.".into(),
                &home.union(&trip_src).cloned().chain(focused.iter().cloned()).collect(),
            ));
            (
                "Possible partner",
                "A close relative or friend could share this routine. The relationship specifically remains low confidence without a person-linked caption, record or confirmation.",
            )
        } else if ix.days(&social).len() >= 3
            && yrs.len() >= 2
            && ix.days(&social).difference(&ix.days(&trip_src)).count() >= 2
            && duo_days.len() >= 2
        {
            contextual.push(ix.sentence(
                "Repeated social settings across years, including dates outside shared trips, favor a friendship hypothesis.".into(),
                &social,
            ));
            (
                "Possible friend",
                "Family members and colleagues may socialize regularly. The setting leaves those alternatives open.",
            )
        } else if let Some(scope) = &circle
            && scope.within_occasions > scope.outside_occasions
        {
            match scope.group.role {
                "Possible work circle" => (
                    "Possible work-circle connection",
                    "A client, visitor or colleague may recur around this group. Independent work settings would clarify their role.",
                ),
                "Possible school or college circle" => (
                    "Possible school-circle connection",
                    "The group may include classmates, staff or visitors. Independent social occasions would help distinguish friendship.",
                ),
                "Possible family circle" | "Recurring residential circle" => (
                    "Shared residential circle",
                    "A friend or family member who joins the same gatherings would fit. A named caption or record could distinguish the exact role.",
                ),
                _ => (
                    "Shared social circle",
                    "These people may be close friends or regularly join the same group. Separate occasions would help distinguish their individual connection.",
                ),
            }
        } else if cross && ix.days(&home).len() >= 2 {
            (
                "Possible household or family circle",
                "A close friend who visits and travels with the group could fit. The exact relationship is open.",
            )
        } else if cross && focused.is_empty() {
            (
                "Recurring personal circle",
                "Family, close friendship and a wider social group all fit these shared occasions.",
            )
        } else if cross {
            (
                "Likely close personal connection",
                "A family member, partner, close friend or colleague who travels with the group could fit.",
            )
        } else if nt >= 2 && ne >= 2 {
            (
                "Longstanding connection at multiple destinations",
                "The pair may meet at destinations through work, family or group events.",
            )
        } else if yrs.len() >= 2 && days.len() >= 3 {
            (
                "Long-running connection",
                "The available settings do not distinguish a family, friendship or professional role.",
            )
        } else {
            continue;
        };
        let title = format!("{} and {} · {role}", ix.names[&a], ix.names[&b]);
        let years = yrs.len();
        let (periods, mut ev) = depth::pair_coverage(
            ix,
            &a,
            &b,
            &shared,
            &[
                ("residential", &home),
                ("work", &work),
                ("study", &school),
                ("social", &social),
                ("travel", &trip_src),
            ],
        );
        let era_rows = ev.split_off(1);
        if !focused.is_empty() || !grouped.is_empty() {
            ev.push(ix.sentence(
                format!("Among shared scenes with saved face counts, {} dates include a photo with exactly two detected faces and {} dates include a photo with additional faces. A date can include both kinds of photos.", ix.days(&focused).len(), ix.days(&grouped).len()),
                &focused.union(&grouped).cloned().collect(),
            ));
        }
        if nb > 0 {
            ev.push(ix.sentence(
                format!(
                    "Pictured together at {}.",
                    counted(nb, "recurring base area")
                ),
                &base_src,
            ));
        }
        if nt > 0 {
            ev.push(ix.sentence(
                format!(
                    "Pictured together during {} across {}.",
                    counted(ne, "trip period"),
                    counted(nt, "distinct destination area")
                ),
                &trip_src,
            ));
        }
        for (label, src) in [
            ("residential", &home),
            ("work", &work),
            ("education", &school),
            ("social", &social),
        ] {
            if !src.is_empty() {
                ev.push(ix.sentence(
                    format!(
                        "The comparison includes {label} setting evidence on {}.",
                        counted(ix.days(src).len(), "date")
                    ),
                    src,
                ));
            }
        }
        // Keep the evidence that distinguishes the role ahead of the historical breakdown.
        ev.splice(1..1, contextual);
        ev.extend(era_rows);
        let interaction = pair_activity(ix, &shared, &a, &b, claims, &frequency);
        if let Some(line) = &interaction {
            ev.insert(0, line.clone());
        }
        let mut separate = BTreeMap::<String, Sources>::new();
        for v in &venues {
            if !v.signals.contains_key("home") {
                continue;
            }
            let seen = |p: &str| -> Sources {
                v.ids
                    .iter()
                    .filter(|s| ix.faces.get(*s).is_some_and(|ps| ps.contains(p)))
                    .cloned()
                    .collect()
            };
            let left = seen(&a);
            let right = seen(&b);
            if !left.is_empty() && !right.is_empty() && ix.days(&left).is_disjoint(&ix.days(&right))
            {
                separate
                    .entry(v.card.title.clone())
                    .or_default()
                    .extend(left.union(&right).cloned());
            }
        }
        if !separate.is_empty() {
            let labels = separate
                .keys()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" and ");
            let ids = separate.values().flatten().cloned().collect();
            ev.insert(0,ix.sentence(format!("Each person also appears on separate dates at these residential venues: {labels}. Shared access is plausible; joint residence remains open."),&ids));
        }
        if let Some(scope) = &circle {
            ev.insert(1, ix.comparison(
                format!("Their strongest recurring group includes {}. The pair shares {} within that circle and {} outside it.",
                    scope.group.title, counted(scope.within_occasions, "occasion"),
                    counted(scope.outside_occasions, "occasion")), &shared, &scope.within));
            if !scope.outside.is_empty() {
                ev.insert(
                    2,
                    ix.comparison(
                        format!(
                            "The pair is pictured outside those group occasions on {}.",
                            counted(ix.days(&scope.outside).len(), "checked date")
                        ),
                        &shared,
                        &scope.outside,
                    ),
                );
            }
        }
        if let Some(scope) = &circle {
            let distinct_groups = circles
                .iter()
                .filter(|g| {
                    g.members.contains(&a)
                        && g.members.contains(&b)
                        && g.frames != scope.group.frames
                })
                .collect::<Vec<_>>();
            if let Some(other) = distinct_groups.first() {
                let other_frames: Sources = other.frames.intersection(&shared).cloned().collect();
                let main_frames: Sources =
                    scope.group.frames.intersection(&shared).cloned().collect();
                let additional: Sources = other_frames.difference(&main_frames).cloned().collect();
                let other_contacts = other
                    .members
                    .difference(&scope.group.members)
                    .map(|id| ix.names[id].as_str())
                    .collect::<Vec<_>>();
                if !additional.is_empty() && !other_contacts.is_empty() {
                    ev.insert(2, ix.sentence(format!("The pair also appears with {} in a different recurring combination, on {} outside the first group's checked frames.",
                        other_contacts.join(", "), counted(ix.days(&additional).len(), "date")), &additional));
                }
            }
        }
        let detail = if role == "Possible partner" && partner_pattern {
            format!(
                "Partner is the leading low-confidence hypothesis. They are pictured together on {} dates across residential settings and {} separate trip periods.",
                days.len(),
                ne
            )
        } else if [
            "Shared social circle",
            "Shared residential circle",
            "Possible work-circle connection",
            "Possible school-circle connection",
        ]
        .contains(&role)
        {
            "Most checked occasions linking the pair are shared with the same recurring group. Their individual relationship is open.".to_owned()
        } else if let Some(line) = interaction {
            format!(
                "{} Their connection is also documented on {} checked dates.",
                line.text,
                days.len()
            )
        } else if cross && focused.is_empty() {
            format!(
                "They appear together in {years} different calendar years across {} checked dates. The photographs support a shared personal circle.",
                days.len(),
            )
        } else if cross {
            format!(
                "The connection spans recurring local surroundings and travel across {years} calendar years. A single trip or event explains only part of that history."
            )
        } else {
            format!(
                "The strongest supported interpretation is {} across the sampled period.",
                role.to_lowercase()
            )
        };
        let mut finding = question(
            ComparisonSection::Circle,
            "relationships",
            vec![a, b],
            title,
            detail,
            alternative,
            65 + usize::from(owner) * 15
                + usize::from(cross) * 12
                + days.len().min(8)
                + yrs.len().min(4)
                + usize::from(stronger == 0) * 4,
            ev,
        );
        let specific = match role {
            "Possible parent and child" | "Possible parent" => Some("parent_child"),
            "Possible partner" | "Possible partners" => Some("partner"),
            "Possible spouses" | "Possible spouse" => Some("spouse"),
            "Possible siblings" | "Possible sibling" => Some("sibling"),
            "Possible extended family" => Some("extended_family"),
            "Likely school or college friends" => Some("school_friend"),
            "Likely colleagues who also socialize" | "Likely colleagues" => Some("colleague"),
            "Possible friend" => Some("friend"),
            _ => None,
        };
        finding.context["comparison"] = json!({
            "kind":"relationship_history", "leading_role":specific,
            "confidence":if specific.is_some() && role.starts_with("Likely") {"moderate"} else {"low"},
            "group":circle.as_ref().map(|g| json!({"members":g.group.members,"inside":g.within_occasions,"outside":g.outside_occasions})) , "periods":periods, "together_days":days.len(),
            "first_together":days.first().map(ToString::to_string), "last_together":days.last().map(ToString::to_string),
            "two_detected_face_days":ix.days(&focused).len(),
            "additional_detected_face_days":ix.days(&grouped).len()
        });
        out.push(finding);
    }
    for b in &bases {
        if b.card.review.is_some() {
            continue;
        }
        let mut ev = Vec::new();
        let mut roles = Vec::new();
        let mut role_support = BTreeMap::new();
        for (tag, label) in [
            ("home", "residential"),
            ("work", "work"),
            ("study", "education"),
            ("social", "social"),
        ] {
            let mut support = Sources::new();
            let mut n = 0;
            for v in &venues {
                if let Some(raw) = v.signals.get(tag) {
                    let hit = overlap(raw, &b.ids);
                    if !hit.is_empty() {
                        n += 1;
                        support.extend(hit);
                    }
                }
            }
            let days = ix.days(&support);
            if days.is_empty() {
                continue;
            }
            let clear = support.iter().any(|s| ix.clear(s, tag));
            if days.len() >= 2 || clear {
                roles.push((tag, days.len(), clear));
                role_support.insert(tag, support.clone());
            }
            ev.push(ix.sentence(
                format!(
                    "Within this base, {label} cues appear on {} across {}.",
                    counted(days.len(), "capture date"),
                    counted(n, "fine venue period")
                ),
                &support,
            ));
        }
        if roles.is_empty() {
            continue;
        }
        roles.sort_by_key(|(_, n, clear)| (std::cmp::Reverse(*n), !*clear));
        let people = named_at(ix, &b.ids);
        let named = names(ix, &people);
        let checked: Sources = b.ids.iter().filter(|s| ix.ordinary(s)).cloned().collect();
        let days = ix.days(&b.ids);
        if days.is_empty() {
            continue;
        }
        let who: Sources = b
            .ids
            .iter()
            .filter(|s| ix.faces.contains_key(*s))
            .cloned()
            .collect();
        if !named.is_empty() {
            ev.push(ix.sentence(format!("Named people pictured here include {named}."), &who));
        }
        let meaningful: Vec<_> = roles
            .iter()
            .filter(|(t, n, _)| *t != "social" && *n >= 2)
            .collect();
        let (tag, n, _) = roles[0];
        let owner_present = ix
            .owner
            .as_ref()
            .is_some_and(|o| people.iter().any(|(id, _)| id == o));
        // Test this pair elsewhere before using it to interpret this base. Exclude
        // every period at the same physical base, including earlier years.
        let same_area: Sources = bases
            .iter()
            .filter(|x| x.card.subjects == b.card.subjects)
            .flat_map(|x| x.ids.iter().cloned())
            .collect();
        let mut circle_support = false;
        for (other, pair) in &owner_pairs {
            let here = overlap(pair, &b.ids);
            if ix.days(&here).len() < 2 {
                continue;
            }
            let away: Sources = pair.difference(&same_area).cloned().collect();
            let outside_days = ix.days(&away);
            let independently_close = outside_days.len() >= 3
                && outside_days
                    .first()
                    .zip(outside_days.last())
                    .is_some_and(|(a, b)| (*b - *a).num_days() >= 90)
                && trips.iter().any(|t| !t.ids.is_disjoint(&away));
            let supplied = claims.iter().find(|c| {
                c.predicate.starts_with("participant_")
                    && c.review.is_some()
                    && c.subjects.contains(other)
                    && ix.owner.as_ref().is_some_and(|o| c.subjects.contains(o))
                    && c.review.as_ref().is_some_and(|r| {
                        let first = r["first"].as_str().and_then(date);
                        let last = r["last"].as_str().and_then(date);
                        matches!(
                            r["role"].as_str(),
                            Some(
                                "partner"
                                    | "spouse"
                                    | "parent"
                                    | "child"
                                    | "sibling"
                                    | "extended_family"
                            )
                        ) && ix
                            .days(&here)
                            .iter()
                            .filter(|d| {
                                first.is_none_or(|f| **d >= f) && last.is_none_or(|l| **d <= l)
                            })
                            .count()
                            >= 2
                    })
            });
            if supplied.is_some() {
                circle_support = true;
                ev.push(ix.sentence(format!("{} is identified in your feedback as family or a partner and is pictured here with the owner on multiple dates in the stated period.",ix.names[other]),&here));
            } else if independently_close {
                circle_support = true;
                ev.push(ix.sentence(format!("{} is pictured with the owner here on {} dates and away from this base on {} dates, including a destination.",ix.names[other],ix.days(&here).len(),outside_days.len()),&here.union(&away).cloned().collect()));
            }
        }
        let mut local = BTreeSet::new();
        let mut off_hours = BTreeSet::new();
        for v in &venues {
            if v.ids.is_subset(&b.ids) && !v.ids.is_empty() {
                let cadence = &v.card.context["capture_cadence"];
                if cadence["home_support"] == true || cadence["work_support"] == true {
                    local.extend(v.ids.iter().cloned());
                    if cadence["home_support"] == true {
                        off_hours.extend(v.ids.iter().cloned());
                    }
                }
            }
        }
        if !off_hours.is_empty() {
            ev.push(ix.sentence("One or more fine venues also have a predominantly evening or weekend capture pattern on known local dates.".into(),&off_hours));
        } else if !local.is_empty() {
            ev.push(ix.sentence(
                "Known local times at one or more fine venues favor weekday daytime visits.".into(),
                &local,
            ));
        }
        let role = if meaningful.len() > 1 {
            "Possible mixed-use base"
        } else {
            match tag {
                "home" if n >= 2 && owner_present && circle_support => "Likely home or family base",
                "home" if n >= 2 && owner_present => "Possible home base",
                "home" => "Residential base candidate",
                "work" => "Possible work base",
                "study" => "Possible education base",
                _ => "Recurring social base",
            }
        };
        let alternative = match tag {
            "home" => {
                "A frequently visited relative’s or friend’s home can produce the same pattern."
            }
            "work" => "Business visits and a workplace close to home can also fit.",
            "study" => "Teaching, visiting and family attendance remain plausible.",
            _ => "A frequently visited venue may belong to someone else.",
        };
        if let Some((_, venue, hit)) = venues
            .iter()
            .map(|v| {
                let hit = overlap(&b.ids, &v.ids);
                (ix.days(&hit).len(), v, hit)
            })
            .filter(|(_, _, hit)| !hit.is_empty())
            .max_by_key(|(n, _, _)| *n)
        {
            let checked_here = hit.intersection(&checked).count();
            let label = &venue.card.title;
            let domestic: Sources = hit
                .iter()
                .filter(|s| ix.clear(s, "home"))
                .cloned()
                .collect();
            let visits: Vec<_> = named_at(ix, &domestic)
                .into_iter()
                .take(4)
                .map(|(p, _)| {
                    let sources: Sources = domestic
                        .iter()
                        .filter(|s| ix.faces.get(*s).is_some_and(|ps| ps.contains(&p)))
                        .cloned()
                        .collect();
                    (p, sources)
                })
                .collect();
            if visits.len() >= 2
                && visits.iter().enumerate().all(|(i, (_, x))| {
                    visits
                        .iter()
                        .skip(i + 1)
                        .all(|(_, y)| ix.days(x).is_disjoint(&ix.days(y)))
                })
            {
                let who = visits
                    .iter()
                    .map(|(p, ids)| format!("{} ({})", ix.names[p], ix.days(ids).first().unwrap()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let ids = visits.iter().flat_map(|(_, s)| s.iter().cloned()).collect();
                ev.insert(0,ix.sentence(format!("Checked residential scenes at {label} show these people on separate dates: {who}. These visits leave household membership open."),&ids));
            }
            ev.insert(0, ix.sentence(format!("{label} accounts for {} of {} capture dates, {} of {} sources and {checked_here} of {} checked photographs in the base period.",ix.days(&hit).len(),days.len(),hit.len(),b.ids.len(),checked.len()),&hit));
        }
        if let Some((competing, _, _)) = roles
            .iter()
            .skip(1)
            .find(|(k, days, _)| *k != "social" && *days >= 2)
        {
            let labels = |tag| match tag {
                "home" => "residential",
                "study" => "education",
                x => x,
            };
            let ids: Sources = role_support[tag]
                .union(&role_support[competing])
                .cloned()
                .collect();
            let lead_days = ix.days(&role_support[tag]);
            let competing_days = ix.days(&role_support[competing]);
            ev.insert(0, ix.comparison(
                format!("The leading {} and competing {} cues have separate support on {} and {} checked dates, respectively, within this base period.", labels(tag), labels(competing), lead_days.difference(&competing_days).count(), competing_days.difference(&lead_days).count()),
                &b.ids,
                &ids,
            ));
        }
        ev.insert(0,ix.sentence(format!("{} capture dates in this 2 km area from {} to {}. {} dates have checked single-scene observations.",days.len(),days.first().unwrap(),days.last().unwrap(),ix.days(&checked).len()),&b.ids));
        let mut finding = question(
            ComparisonSection::Bases,
            "places",
            b.card.subjects.clone(),
            format!("{} · {role}", b.card.title),
            format!(
                "The finer venues give this base a {} context during the observed period.",
                if meaningful.len() > 1 {
                    "mixed"
                } else {
                    match tag {
                        "home" => "residential",
                        "study" => "school or college",
                        s => s,
                    }
                }
            ),
            alternative,
            60 + n.min(10) * 2 + usize::from(owner_present) * 5 + usize::from(circle_support) * 8,
            ev,
        );
        finding.context["comparison"] = json!({
            "kind":"base_role","region":b.card.title.split(" · ").next(),
            "leading_role":tag,"leading_role_days":n,"checked_days":ix.days(&checked).len(),
            "capture_days":days.len(),"alternatives":roles
        });
        out.push(finding);
    }
    chapters(ix, &bases, &trips, &venues, claims, out);
}
fn chapters(
    ix: &Index,
    bases: &[Setting],
    trips: &[Setting],
    venues: &[Setting],
    claims: &[&Claim],
    out: &mut Vec<Claim>,
) {
    let mut regions = BTreeMap::<String, Vec<&Setting>>::new();
    for t in trips {
        if !t.ids.is_empty() {
            regions
                .entry(
                    t.card.context["place_id"]
                        .as_str()
                        .unwrap_or(&t.card.title)
                        .into(),
                )
                .or_default()
                .push(t);
        }
    }
    let mut locations = BTreeMap::new();
    for v in venues {
        if let Some(place) = v.card.context["place_id"].as_str() {
            for id in &v.ids {
                locations.insert(id.as_str(), (place, v.card.title.as_str()));
            }
        }
    }
    for mut trips in regions.into_values() {
        let title = &trips[0].card.title;
        trips.sort_by_key(|t| t.card.context["first"].as_str());
        let mut ev = Vec::new();
        let mut participants = Sources::new();
        for t in &trips {
            let p = named_at(ix, &t.ids);
            let who = names(ix, &p);
            let days = ix.days(&t.ids);
            if days.is_empty() {
                continue;
            }
            let mut detail = format!(
                "{} to {} · captures on {}.",
                days.first().unwrap(),
                days.last().unwrap(),
                counted(days.len(), "distinct date")
            );
            let illustrated: Sources = t
                .ids
                .iter()
                .filter(|s| ix.faces.contains_key(*s))
                .cloned()
                .collect();
            if !who.is_empty() {
                detail.push_str(&format!(" Pictured at the destination: {who}."));
                participants.extend(p.into_iter().map(|(id, _)| id));
            }
            let mut line = ix.sentence(
                detail,
                if illustrated.is_empty() {
                    &t.ids
                } else {
                    &illustrated
                },
            );
            // Keep the source population for the capture dates as well as face examples.
            line.sources = t.ids.clone();
            ev.push(line);
        }
        if ev.is_empty() || trips.len() == 1 && participants.is_empty() {
            continue;
        }
        // All destination periods compete before the budget is applied.
        ev.sort_by_key(|line| std::cmp::Reverse(line.text.contains("Pictured at the destination")));
        let named_periods = trips
            .iter()
            .filter(|t| t.ids.iter().any(|s| ix.faces.contains_key(s)))
            .count();
        let mut activity = visit_activity(ix, &trips, &locations);
        let has_repeated_venue = !activity.is_empty();
        let activity_summary = activity.first().map(|r| r.text.clone());
        let population = trips.iter().flat_map(|t| t.ids.iter().cloned()).collect();
        activity.push(ix.sentence(format!("Across {} destination periods, {named_periods} include a checked photo with a named person.",trips.len()),&population));
        activity.append(&mut ev);
        let ev = activity;
        let n = trips.len();
        let mut visit = question(
            ComparisonSection::Chapters,
            "life_events",
            participants.into_iter().collect(),
            format!(
                "{title} · {}",
                if n > 1 {
                    "return visits"
                } else {
                    "pictured visitors"
                }
            ),
            activity_summary.unwrap_or_else(|| {
                format!(
                    "The library records {} here.",
                    counted(n, "destination period")
                )
            }),
            "People pictured at the destination may have arrived separately. The archive may have multiple photographers.",
            54 + n.min(6) * 3 + named_periods.min(4) + usize::from(has_repeated_venue) * 10,
            ev,
        );
        visit.context["comparison"] =
            json!({"kind":"visit_history","episodes":n,"checked_named_episodes":named_periods});
        out.push(visit);
    }
    let mut major: Vec<_> = bases
        .iter()
        .filter(|b| ix.days(&b.ids).len() >= 8)
        .collect();
    major.sort_by_key(|b| b.card.context["first"].as_str());
    for pair in major.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (Some(end), Some(start)) = (
            a.card.context["last"].as_str().and_then(date),
            b.card.context["first"].as_str().and_then(date),
        ) else {
            continue;
        };
        if a.card.subjects == b.card.subjects || start <= end || (start - end).num_days() > 730 {
            continue;
        }
        let place = |s: &Setting| s.card.title.split(" · ").next().unwrap_or("").to_string();
        if place(a) == place(b) {
            continue;
        }
        // In a shared library other bases can overlap both periods. Only describe
        // a shift when these regions lead the local evidence on their own side.
        let dominant = |region: String, anchor: NaiveDate, before: bool| {
            let mut dates = BTreeMap::<String, Dates>::new();
            for area in bases {
                let ds = dates.entry(place(area)).or_default();
                ds.extend(ix.days(&area.ids).into_iter().filter(|d| {
                    let offset = if before {
                        (anchor - *d).num_days()
                    } else {
                        (*d - anchor).num_days()
                    };
                    (0..=180).contains(&offset)
                }));
            }
            let count = dates.get(&region).map_or(0, Dates::len);
            count >= 8
                && dates
                    .iter()
                    .filter(|(k, _)| **k != region)
                    .all(|(_, v)| v.len() < count)
        };
        if !dominant(place(a), end, true) || !dominant(place(b), start, false) {
            continue;
        }
        let mut ev = vec![];
        for v in [a, b] {
            let p = named_at(ix, &v.ids);
            let who = names(ix, &p);
            ev.push(ix.sentence(
                format!(
                    "{} recurs on {} dates ({} to {}). {}",
                    v.card.title,
                    ix.days(&v.ids).len(),
                    v.card.context["first"].as_str().unwrap_or("unknown"),
                    v.card.context["last"].as_str().unwrap_or("unknown"),
                    if who.is_empty() {
                        String::new()
                    } else {
                        format!("People pictured include {who}.")
                    }
                ),
                &v.ids,
            ));
        }
        let before: Sources = a
            .ids
            .iter()
            .filter(|s| (0..=180).contains(&(end - ix.dates[*s]).num_days()))
            .cloned()
            .collect();
        let after: Sources = b
            .ids
            .iter()
            .filter(|s| (0..=180).contains(&(ix.dates[*s] - start).num_days()))
            .cloned()
            .collect();
        let change = depth::compare_periods(ix, &before, &after);
        let axes = change.axes;
        ev.extend(change.rows);
        let gap = (start - end).num_days();
        ev.push(ix.sentence(format!(
            "The last dated observation in the earlier base period and the first in the later base period are {gap} days apart. The transition date is open within that interval."
        ), &a.ids.iter().filter(|s| ix.dates[*s] == end).chain(b.ids.iter().filter(|s| ix.dates[*s] == start)).cloned().collect()));
        if let Some(previous) = bases
            .iter()
            .filter(|v| {
                v.card.subjects == a.card.subjects
                    && v.card.context["first"].as_str().is_some()
                    && v.card.context["last"]
                        .as_str()
                        .zip(a.card.context["first"].as_str())
                        .is_some_and(|(last, first)| last < first)
            })
            .max_by_key(|v| v.card.context["last"].as_str())
        {
            ev.push(ix.sentence(format!("An earlier, separate period in the same local area ran from {} to {} ({} dates).",previous.card.context["first"].as_str().unwrap(),previous.card.context["last"].as_str().unwrap(),ix.days(&previous.ids).len()),&previous.ids));
        }
        let mut checked_sides = 0;
        for (side, area, window) in [("late", a, &before), ("early", b, &after)] {
            let signal = [
                ("home", "residential"),
                ("work", "work"),
                ("study", "education"),
                ("social", "social"),
            ]
            .into_iter()
            .filter_map(|(tag, label)| {
                let examples: Sources = window
                    .iter()
                    .filter(|id| ix.clear(id, tag))
                    .cloned()
                    .collect();
                let dates = ix.days(&examples).len();
                (dates >= 2).then_some((dates, label, examples))
            })
            .max_by_key(|(days, _, _)| *days);
            if let Some((days, label, sources)) = signal {
                checked_sides += 1;
                let checked = window
                    .iter()
                    .filter(|id| ix.ordinary(id))
                    .cloned()
                    .collect();
                ev.push(ix.comparison(format!(
                    "In the {side} comparison window at {}, {label} cues were checked on {days} of {} single-scene dates.",
                    area.card.title, ix.days(&checked).len()
                ), &checked, &sources));
            }
        }
        let region_a = place(a);
        let region_b = place(b);
        let mut between = Vec::new();
        let mut returns = Sources::new();
        for region in claims.iter().filter(|c| c.predicate == "observed_area") {
            let ids = ix.independent(region.source_ids.clone());
            if region.title != region_a && region.title != region_b {
                let hit: Sources = ids
                    .iter()
                    .filter(|s| ix.dates[*s] > end && ix.dates[*s] < start)
                    .cloned()
                    .collect();
                if !hit.is_empty() {
                    between.push((ix.days(&hit).len(), &region.title, hit));
                }
            }
            if region.title == region_a {
                returns.extend(ids.into_iter().filter(|s| ix.dates[s] > start));
            }
        }
        if let Some((n, name, src)) = between.into_iter().max_by_key(|(n, _, _)| *n) {
            ev.push(ix.sentence(
                format!(
                    "The {}-day interval also includes {n} dated days in {name}.",
                    (start - end).num_days()
                ),
                &src,
            ));
        }
        if !returns.is_empty() {
            ev.push(ix.sentence(
                format!(
                    "The earlier region appears again on {} dates after the later base starts.",
                    ix.days(&returns).len()
                ),
                &returns,
            ));
        }
        let mut shift = question(
            ComparisonSection::Chapters,
            "life_events",
            vec![],
            format!(
                "A shift from {} to {}",
                place(a).trim_start_matches("Near "),
                place(b).trim_start_matches("Near ")
            ),
            format!(
                "One recurring base period ends in {} and the next starts in {}. A change in the center of photographed activity is plausible.",
                end.format("%B %Y"),
                start.format("%B %Y")
            ),
            "A move, a change of photographer or a change in what was photographed could each explain this sequence.",
            74 + checked_sides + 3 * axes,
            ev,
        );
        shift.context["comparison"] = json!({"kind":"base_shift","earlier_end":end.to_string(),"later_start":start.to_string(),"gap_days":gap,"changed_contexts":axes});
        out.push(shift);
    }
    // Some long-term changes can happen entirely within the same region.
    for base in major {
        let mut years = BTreeMap::<i32, Sources>::new();
        for source in &base.ids {
            if ix.ordinary(source) {
                years
                    .entry(ix.dates[source].year())
                    .or_default()
                    .insert(source.clone());
            }
        }
        for ((&year, before), (&next, after)) in years.iter().zip(years.iter().skip(1)) {
            if next != year + 1 {
                continue;
            }
            let change = depth::compare_periods(ix, before, after);
            if change.axes < 2 {
                continue;
            }
            let mut chapter = question(
                ComparisonSection::Chapters,
                "life_events",
                vec![],
                format!(
                    "A change in routines around {} · {year}–{next}",
                    base.card.title.trim_start_matches("Near ")
                ),
                format!(
                    "At the same recurring base, {} kinds of checked evidence changed between {year} and {next}.",
                    change.axes
                ),
                "A shift in what the library recorded can produce the same pattern. The reason for the change remains open.",
                76 + change.axes * 3,
                change.rows,
            );
            chapter.context["comparison"] =
                json!({"kind":"routine_shift","changed_contexts":change.axes});
            out.push(chapter);
        }
    }
}
