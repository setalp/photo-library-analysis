//! Form sustained chapters from dated routines. Visits and milestones can
//! explain a chapter without becoming equivalent to its boundaries.
use super::*;
use chrono::Datelike;

struct Routine<'a> {
    base: &'a Claim,
    first: NaiveDate,
    last: NaiveDate,
    sources: Sources,
    home: Option<&'a sites::Site>,
    work: Option<&'a sites::Site>,
    people: Vec<(String, usize)>,
    activity: Option<(String, Sources)>,
}

pub(super) fn add(
    ix: &Index,
    claims: &[&Claim],
    sites: &[sites::Site],
    circles: &[cohorts::Cohort],
    out: &mut Vec<Claim>,
) {
    let setting = |s: &sites::Site, tag| s.claim.context["comparison"]["leading_role"] == tag;
    let owner = ix.owner.as_ref();
    let mut routines = Vec::new();
    for base in claims
        .iter()
        .copied()
        .filter(|c| c.predicate == "base_area_candidate")
    {
        let sources = ix.independent(base.source_ids.iter().cloned());
        let dates = ix.days(&sources);
        let Some((&first, &last)) = dates.first().zip(dates.last()) else {
            continue;
        };
        if dates.len() < 8 || (last - first).num_days() < 84 {
            continue;
        }
        let choose_site = |tag| {
            sites
                .iter()
                .filter(|s| setting(s, tag))
                .filter_map(|s| {
                    let cue_sources: Sources = s.cues.intersection(&sources).cloned().collect();
                    let n = ix.days(&cue_sources).len();
                    (n >= 2).then_some((n, s))
                })
                .max_by_key(|(n, s)| {
                    (
                        s.claim.context["comparison"]["confidence"] == "moderate",
                        *n,
                    )
                })
                .map(|(_, s)| s)
        };
        let named_with_owner = sources
            .iter()
            .filter(|s| owner.is_some_and(|p| ix.faces.get(*s).is_some_and(|ps| ps.contains(p))))
            .cloned()
            .collect();
        let people: Vec<_> = super::social::named_at(ix, &named_with_owner)
            .into_iter()
            .filter(|(id, n)| Some(id) != owner && *n >= 2)
            .take(3)
            .collect();
        let mut activities = BTreeMap::<String, Sources>::new();
        for source in &named_with_owner {
            for row in ix.scenes[source]
                .observation
                .person_observations
                .iter()
                .flatten()
            {
                if ix.face_person.get(&row.face_id) == owner
                    && let Some(topic) = super::topics::topic(&row.action, false)
                {
                    activities.entry(topic).or_default().insert(source.clone());
                }
            }
        }
        let activity = activities
            .into_iter()
            .filter(|(_, s)| {
                ix.days(s)
                    .into_iter()
                    .map(|d| (d.year(), d.month()))
                    .collect::<BTreeSet<_>>()
                    .len()
                    >= 2
            })
            .max_by_key(|(_, s)| ix.days(s).len());
        let (home, work) = (choose_site("home"), choose_site("work"));
        if home.is_none() && work.is_none() && people.is_empty() && activity.is_none() {
            continue;
        }
        routines.push(Routine {
            base,
            first,
            last,
            sources,
            home,
            work,
            people,
            activity,
        });
    }
    // Prefer a coherent dated sequence. The places section still shows
    // concurrently observed residential or work locations in full.
    routines.sort_by_key(|r| {
        let cues = usize::from(r.home.is_some())
            + usize::from(r.work.is_some())
            + usize::from(!r.people.is_empty())
            + usize::from(r.activity.is_some());
        (
            std::cmp::Reverse(cues),
            std::cmp::Reverse(ix.days(&r.sources).len()),
            r.first,
            &r.base.id,
        )
    });
    let mut sequence: Vec<Routine<'_>> = Vec::new();
    for routine in routines {
        if sequence.iter().any(|p| {
            let overlap = (p.last.min(routine.last) - p.first.max(routine.first)).num_days();
            let shorter = (p.last - p.first)
                .num_days()
                .min((routine.last - routine.first).num_days());
            overlap > 0 && overlap * 2 >= shorter
        }) {
            continue;
        }
        sequence.push(routine);
    }
    sequence.sort_by_key(|r| r.first);
    for (i, r) in sequence.iter().enumerate() {
        let region = r
            .base
            .title
            .split(" · ")
            .next()
            .unwrap_or(&r.base.title)
            .trim_start_matches("Near ");
        let locality = r
            .home
            .or(r.work)
            .and_then(|s| s.claim.context["comparison"]["region"].as_str())
            .map(|s| s.trim_start_matches("Near "))
            .unwrap_or(region);
        let date_label = if r.first.year() == r.last.year() {
            r.first.year().to_string()
        } else {
            format!("{}–{}", r.first.year(), r.last.year())
        };
        let title = if r.home.is_some() && r.work.is_some() {
            format!("Residential and work routines around {locality} · {date_label}")
        } else if r.work.is_some() {
            format!("A recurring workplace around {locality} · {date_label}")
        } else if let Some((id, _)) = r.people.first() {
            format!(
                "A recurring routine with {} around {locality} · {date_label}",
                ix.names[id]
            )
        } else if r.home.is_none()
            && let Some((activity, _)) = &r.activity
        {
            format!("Recurring {activity} around {locality} · {date_label}")
        } else {
            format!("A residential routine around {locality} · {date_label}")
        };
        let dates = ix.days(&r.sources);
        let months = dates
            .iter()
            .map(|d| (d.year(), d.month()))
            .collect::<BTreeSet<_>>()
            .len();
        let mut evidence = vec![ix.sentence(
            format!(
                "This local area recurs on {} across {} from {} to {}.",
                counted(dates.len(), "capture date"),
                counted(months, "calendar month"),
                r.first,
                r.last
            ),
            &r.sources,
        )];
        for s in [r.home, r.work].into_iter().flatten() {
            let cues: Sources = s.cues.intersection(&r.sources).cloned().collect();
            evidence.push(ix.comparison(
                format!(
                    "{} has supporting setting cues on {} within this chapter.",
                    s.claim.title,
                    counted(ix.days(&cues).len(), "date")
                ),
                &s.sources.intersection(&r.sources).cloned().collect(),
                &cues,
            ));
        }
        for (id, n) in &r.people {
            let shared: Sources = r
                .sources
                .iter()
                .filter(|s| {
                    ix.faces
                        .get(*s)
                        .is_some_and(|ps| ps.contains(id) && owner.is_some_and(|o| ps.contains(o)))
                })
                .cloned()
                .collect();
            evidence.push(ix.sentence(
                format!(
                    "{} is photographed with the owner on {} in this area.",
                    ix.names[id],
                    counted(*n, "checked date")
                ),
                &shared,
            ));
        }
        if let Some((circle, frames)) = circles
            .iter()
            .filter_map(|circle| {
                let scope: Sources = circle.frames.intersection(&r.sources).cloned().collect();
                (ix.days(&scope).len() >= 2).then_some((circle, scope))
            })
            .max_by_key(|(_, scope)| ix.days(scope).len())
        {
            evidence.push(ix.sentence(format!("The recurring circle of {} is pictured together locally on {} during this phase.",
                circle.title, counted(ix.days(&frames).len(), "checked date")), &frames));
        }
        let within = |d: &NaiveDate| r.first <= *d && *d <= r.last;
        if let Some((label, sources)) = &r.activity {
            evidence.push(ix.sentence(
                format!(
                    "The owner is pictured {label} on {} across this period.",
                    counted(ix.days(sources).len(), "checked date")
                ),
                sources,
            ));
        }
        for record in claims
            .iter()
            .filter(|c| {
                c.domain == "work_education"
                    && c.status == "source-stated"
                    && owner.is_some_and(|o| c.subjects.contains(o))
            })
            .filter(|c| {
                c.context["effective_day"]
                    .as_str()
                    .and_then(date)
                    .is_some_and(|d| within(&d))
            })
            .take(2)
        {
            let ids = ix.independent(record.source_ids.iter().cloned());
            if !ids.is_empty() {
                evidence.push(ix.sentence(
                    format!(
                        "An owner-linked {} record gives a stated date of {} during this phase. {}",
                        record.predicate,
                        record.context["effective_day"].as_str().unwrap(),
                        record.detail
                    ),
                    &ids,
                ));
            }
        }
        let mut trip_days = Dates::new();
        let mut trip_sources = Sources::new();
        for trip in claims.iter().filter(|c| c.predicate == "trip_candidate") {
            let ids: Sources = strings(&trip.context["destination_source_ids"])
                .into_iter()
                .filter(|s| ix.dates.get(s).is_some_and(within) && !ix.restricted.contains(s))
                .collect();
            trip_days.extend(ix.days(&ids));
            trip_sources.extend(ids);
        }
        if !trip_sources.is_empty() {
            evidence.push(ix.sentence(
                format!(
                    "The same calendar span contains {} at candidate trip destinations.",
                    counted(trip_days.len(), "capture date")
                ),
                &trip_sources,
            ));
        }
        if let Some(prev) = i.checked_sub(1).and_then(|i| sequence.get(i)) {
            let gap = (r.first - prev.last).num_days();
            if (-183..=730).contains(&gap) {
                let boundary: Sources = prev
                    .sources
                    .iter()
                    .filter(|s| ix.dates[*s] == prev.last)
                    .chain(r.sources.iter().filter(|s| ix.dates[*s] == r.first))
                    .cloned()
                    .collect();
                let timing = if gap > 0 {
                    format!(
                        "The preceding observed routine ends on {}. The first capture here is on {}, {} later.",
                        prev.last,
                        r.first,
                        counted(gap as usize, "day")
                    )
                } else {
                    format!(
                        "This routine first appears on {}. The preceding area remains in the photos through {}, so both routines occur during the transition.",
                        r.first, prev.last
                    )
                };
                evidence.push(ix.sentence(timing, &boundary));
                let tail: Sources = prev
                    .sources
                    .iter()
                    .filter(|s| (prev.last - ix.dates[*s]).num_days() <= 120)
                    .cloned()
                    .collect();
                let head: Sources = r
                    .sources
                    .iter()
                    .filter(|s| (ix.dates[*s] - r.first).num_days() <= 120)
                    .cloned()
                    .collect();
                evidence.extend(super::depth::compare_periods(ix, &tail, &head).rows);
            }
        }
        let comparison = if evidence.len() >= 2 {
            "The captured routine supports a distinct chapter. The dates mark the first and last observed evidence in this chapter."
        } else {
            "The location recurs over a sustained period."
        };
        let mut phase = question(
            ComparisonSection::Chapters,
            "life_events",
            r.people.iter().map(|p| p.0.clone()).collect(),
            title,
            comparison.into(),
            "An overlapping routine or a gap in photography can change the apparent boundaries.",
            110 + dates.len().min(25),
            evidence,
        );
        phase.context["phase_area_sources"] = json!(r.sources);
        phase.context["comparison"] = json!({"kind":"life_phase","track":"Place and routines","region":region,"first":r.first.to_string(),"last":r.last.to_string(),
            "capture_days":dates.len(),"months":months,"travel_capture_days":trip_days.len()});
        out.push(phase);
    }
    let Some(owner) = owner else {
        return;
    };
    let mut used_tracks = BTreeSet::new();
    for circle in circles.iter().filter(|g| g.members.contains(owner)) {
        let (tag, label) = match circle.role {
            "Possible work circle" => ("work", "Work"),
            "Possible school or college circle" => ("study", "Study"),
            _ => continue,
        };
        let evidence = &circle.contexts[tag];
        let days = ix.days(evidence);
        let Some((&first, &last)) = days.first().zip(days.last()) else {
            continue;
        };
        if days.len() < 3
            || (last - first).num_days() < 84
            || !used_tracks.insert((tag, first, last))
        {
            continue;
        }
        let row = ix.sentence(
            format!(
                "{} share clear {tag} settings on {} from {first} to {last}.",
                circle.title,
                counted(days.len(), "checked date")
            ),
            evidence,
        );
        let mut phase = question(
            ComparisonSection::Chapters,
            "life_events",
            circle.members.iter().cloned().collect(),
            format!("{label} circle with {} · {}", circle.title, first.year()),
            format!("A sustained {tag} circle is visible across this period."),
            "These dates describe the photographed routine. The institutional role and its formal dates remain open.",
            125 + days.len().min(15),
            vec![row],
        );
        phase.context["comparison"] = json!({"kind":"life_phase","track":label,"first":first.to_string(),"last":last.to_string(),"capture_days":days.len()});
        out.push(phase);
    }
}
