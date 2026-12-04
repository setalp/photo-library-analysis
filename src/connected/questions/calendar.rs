use super::*;
use chrono::{Datelike, Duration};

fn occasion(text: &str) -> Option<String> {
    let t = text.to_lowercase();
    if [
        "not a ",
        "not an ",
        "possibly",
        "looks like",
        "poster",
        "on a screen",
        "on the screen",
        "invitation",
        "forwarded",
    ]
    .iter()
    .any(|x| t.contains(x))
    {
        return None;
    }
    // A literal event field can name a local tradition in any language.
    // An unlabeled caption, filename or nearby face does not supply an event name.
    if let Some((field, value)) = text.split_once([':', '：']) {
        let label = value.trim();
        if matches!(
            field.trim().to_lowercase().as_str(),
            "event" | "occasion" | "festival" | "événement" | "evento" | "आयोजन"
        ) && (3..=50).contains(&label.chars().count())
            && label.chars().all(|c| {
                c.is_alphabetic()
                    || matches!(c, ' ' | '-' | '’' | '\'')
                    || (unicode_ident::is_xid_continue(c) && !c.is_numeric() && c != '_')
            })
        {
            return Some(label.to_owned());
        }
    }
    let words = format!(
        " {} ",
        t.split(|c: char| !unicode_ident::is_xid_continue(c) || c == '_')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    );
    for (label, terms) in [
        ("Diwali", &["diwali", "deepavali", "दिवाली", "दीपावली"][..]),
        ("Holi", &["holi", "होली"][..]),
        ("Eid", &["eid", "ईद"][..]),
        ("Christmas", &["christmas", "navidad", "noël"][..]),
        ("New Year", &["new year", "नव वर्ष"][..]),
        (
            "Lunar New Year",
            &["lunar new year", "spring festival", "春节"][..],
        ),
        (
            "Birthday",
            &["birthday", "cumpleaños", "जन्मदिन", "blowing out candles"][..],
        ),
        (
            "Anniversary",
            &["anniversary", "सालगिरह", "वर्षगांठ", "aniversario"][..],
        ),
        (
            "Graduation",
            &["graduation", "commencement ceremony", "दीक्षांत"][..],
        ),
        ("Wedding", &["wedding", "marriage ceremony", "विवाह"][..]),
    ]
    .into_iter()
    .rev()
    {
        if terms.iter().any(|s| words.contains(&format!(" {s} "))) {
            return Some(label.to_owned());
        }
    }
    None
}
fn season(d: NaiveDate) -> i32 {
    NaiveDate::from_ymd_opt(2000, d.month(), d.day())
        .unwrap()
        .ordinal0() as i32
}
fn distance(a: i32, b: i32) -> i32 {
    let n = (a - b).abs();
    n.min(366 - n)
}
fn annual_detail(dates: &Dates) -> String {
    dates
        .iter()
        .map(|d| d.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}
fn peak(day: NaiveDate, population: &BTreeMap<NaiveDate, Sources>) -> Option<bool> {
    let n = population.get(&day).map_or(0, Sources::len);
    if n == 0 {
        return None;
    }
    let mut active = 0;
    let mut nearby = 0;
    let mut weekday = 0;
    for offset in (-28..=28).filter(|&n| n != 0) {
        let count = day
            .checked_add_signed(Duration::days(offset))
            .and_then(|d| population.get(&d))
            .map_or(0, Sources::len);
        nearby += count;
        active += usize::from(count > 0);
        if offset % 7 == 0 {
            weekday += count;
        }
    }
    (active >= 4).then_some(
        n >= 5 && n as f64 >= 2.0 * (1.0 + (nearby as f64 / 56.).max(weekday as f64 / 8.)),
    )
}
fn recurring_circle(ix: &Index, dates: &Dates, circles: &[cohorts::Cohort]) -> Option<EvidenceRow> {
    let (circle, years, evidence) = circles.iter().find_map(|c| {
        let hit: Sources = c
            .frames
            .iter()
            .filter(|s| dates.contains(&ix.dates[*s]))
            .cloned()
            .collect();
        let years = ix
            .days(&hit)
            .iter()
            .map(|d| d.year())
            .collect::<BTreeSet<_>>()
            .len();
        (years >= 2).then_some((c, years, hit))
    })?;
    Some(ix.sentence(
        format!(
            "The same named circle ({}) is pictured together across {} on these dates.",
            circle.title,
            counted(years, "year")
        ),
        &evidence,
    ))
}

pub(super) fn add(
    ix: &Index,
    inv: &Inventory,
    ocr: &BTreeMap<String, Value>,
    claims: &[&Claim],
    circles: &[cohorts::Cohort],
    out: &mut Vec<Claim>,
) {
    let mut by_day: BTreeMap<NaiveDate, Sources> = BTreeMap::new();
    let mut camera_days = BTreeMap::<NaiveDate, Sources>::new();
    let mut title_cues = BTreeMap::<String, Sources>::new();
    let mut cues: BTreeMap<(String, Option<String>), BTreeMap<NaiveDate, Sources>> =
        BTreeMap::new();
    let mut seen = BTreeSet::new();
    for a in &inv.assets {
        let Some(&day) = ix.dates.get(&a.id) else {
            continue;
        };
        if ix.restricted.contains(&a.id)
            || ix.scenes.contains_key(&a.id) && !ix.ordinary(&a.id)
            || !seen.insert(ix.groups.get(&a.id).unwrap_or(&a.id))
        {
            continue;
        }
        by_day.entry(day).or_default().insert(a.id.clone());
        if a.origin == "possible_camera"
            && a.metadata.values.iter().any(|v| {
                v.field == "camera_model" && v.value.as_str().is_some_and(|s| !s.trim().is_empty())
            })
        {
            camera_days.entry(day).or_default().insert(a.id.clone());
        }
        let mut found = BTreeSet::new();
        for s in a
            .metadata
            .values
            .iter()
            .filter(|v| matches!(v.field.as_str(), "title" | "description"))
        {
            if let Some(label) = s.value.as_str().and_then(occasion) {
                if s.field == "title" {
                    title_cues
                        .entry(label.clone())
                        .or_default()
                        .insert(a.id.clone());
                }
                found.insert((label, None));
            }
        }
        if let Some(g) = ix.scenes.get(&a.id) {
            for v in &g.observation.visible {
                if let Some(label) = occasion(&v.detail) {
                    found.insert((label, None));
                }
            }
            for r in g.observation.person_observations.iter().flatten() {
                if let Some(label) = occasion(&r.action) {
                    // A face in a crowd does not establish the birthday subject.
                    let actor = (label == "Birthday"
                        && r.action.to_lowercase().contains("blowing out candles"))
                    .then(|| ix.face_person.get(&r.face_id).cloned())
                    .flatten();
                    found.insert((label, actor));
                }
            }
            if ix.ordinary(&a.id) {
                for row in ocr
                    .get(&a.id)
                    .into_iter()
                    .flat_map(|v| v["ocr"].as_array())
                    .flatten()
                {
                    if row["confidence"].as_f64().unwrap_or(0.) >= 0.8
                        && let Some(label) = row["text"].as_str().and_then(occasion)
                    {
                        found.insert((label, None));
                    }
                }
            }
        }
        // If the same source has a face-linked cue, avoid a second anonymous event.
        for (label, person) in &found {
            if person.is_none() && found.iter().any(|(l, p)| l == label && p.is_some()) {
                continue;
            }
            cues.entry((label.to_string(), person.clone()))
                .or_default()
                .entry(day)
                .or_default()
                .insert(a.id.clone());
        }
    }
    let mut explained = Dates::new();
    for ((label, person), mut days) in cues {
        let fixed = matches!(
            label.as_str(),
            "Birthday" | "Anniversary" | "New Year" | "Christmas"
        );
        let window = if fixed { 6 } else { 42 };
        while !days.is_empty() {
            let best = days
                .keys()
                .copied()
                .max_by_key(|d| {
                    let yrs: BTreeSet<_> = days
                        .keys()
                        .filter(|e| distance(season(*d), season(**e)) <= window)
                        .map(|e| e.year())
                        .collect();
                    (yrs.len(), days[d].len(), std::cmp::Reverse(*d))
                })
                .unwrap();
            let nearby: Vec<_> = days
                .keys()
                .copied()
                .filter(|d| distance(season(best), season(*d)) <= window)
                .collect();
            let mut episodes = BTreeMap::new();
            for d in nearby {
                episodes.insert(d, days.remove(&d).unwrap());
            }
            let dates: Dates = episodes.keys().copied().collect();
            let years: BTreeSet<_> = dates.iter().map(|d| d.year()).collect();
            let recurring = years.len() >= 2 && !matches!(label.as_str(), "Wedding" | "Graduation");
            let sources: Sources = episodes.values().flatten().cloned().collect();
            if !recurring
                && claims.iter().any(|c| {
                    c.predicate == "observed_occasion"
                        && c.context["occasion"] == label
                        && c.source_ids.iter().any(|s| sources.contains(s))
                })
            {
                continue;
            }
            let label_only = person.is_none();
            if !recurring && sources.len() < 2 && !ix.ordinary(sources.first().unwrap()) {
                continue;
            }
            let name = person.as_ref().and_then(|id| ix.names.get(id));
            let title = if let Some(name) = name {
                format!("{name} · possible birthday celebration")
            } else if recurring {
                format!("{label} across {} years", years.len())
            } else {
                format!("{label} · {}", best.format("%B %Y"))
            };
            let interpretation = if recurring && label_only {
                format!(
                    "{label} cues recur around this part of the year. A recurring celebration is plausible."
                )
            } else if recurring {
                format!(
                    "A candle-blowing action linked to {} recurs in different years. These may be celebrations of their birthday.",
                    name.unwrap()
                )
            } else {
                format!(
                    "A dated group of photos carries a {label} cue in saved titles, text or scene observations."
                )
            };
            let detail = format!(
                "{} photos on {} capture dates. Examples include {}.",
                sources.len(),
                dates.len(),
                annual_detail(&dates.iter().copied().take(4).collect())
            );
            let mut ev = vec![ix.sentence(detail, &sources)];
            if let Some(titles) = title_cues.get(&label) {
                let hit: Sources = titles.intersection(&sources).cloned().collect();
                if !hit.is_empty() {
                    ev.insert(0,ix.sentence(format!("The saved titles of {} photos explicitly name {label}, across {} capture dates. Repeated filenames within a batch share the same label.",hit.len(),ix.days(&hit).len()),&hit));
                }
            }
            explained.extend(&dates);
            ev.extend(recurring_circle(ix, &dates, circles));
            ev.extend(depth::recurrence(ix, &dates, &by_day));
            let mut finding = question(
                ComparisonSection::Calendar,
                "important_dates",
                person.iter().cloned().collect(),
                title,
                interpretation,
                "A label or celebration date can describe a gathering before or after the actual occasion. It does not establish attendance or the legal date.",
                if recurring {
                    86 + years.len().min(9)
                } else {
                    52
                },
                ev,
            );
            finding.context["comparison"] =
                json!({"kind":"occasion","years":years,"named_celebrant_cue":person.is_some()});
            out.push(finding);
        }
    }
    // Use local exposure and comparable weekdays. One very large day gets one vote in its year.
    let mut peaks = BTreeMap::<(u32, u32), Vec<NaiveDate>>::new();
    for day in by_day.keys().copied() {
        if !explained.contains(&day) && peak(day, &by_day) == Some(true) {
            peaks.entry((day.month(), day.day())).or_default().push(day);
        }
    }
    let mut background = BTreeMap::<(i32, u32), usize>::new();
    for d in peaks.values().flatten() {
        *background.entry((d.year(), d.month())).or_default() += 1;
    }
    let covered: BTreeSet<_> = by_day.keys().map(|d| (d.year(), d.month())).collect();
    for rows in peaks.values().filter(|r| r.len() >= 3) {
        let dates: Dates = rows.iter().copied().collect();
        let sources = dates
            .iter()
            .flat_map(|d| by_day[d].iter().cloned())
            .collect();
        let n = rows.len();
        // Compare with the expected number of matches if this month's peaks
        // landed on random dates in each represented year. A descriptive screen,
        // not a calibrated probability that a personal occasion occurred.
        let month = rows[0].month();
        let expected: f64 = covered
            .iter()
            .filter(|(_, m)| *m == month)
            .map(|k| background.get(k).copied().unwrap_or(0) as f64 / 30.44)
            .sum();
        if (n as f64) < 3.0 * expected {
            continue;
        }
        let dt = rows[0].format("%B %-d");
        let detail = rows
            .iter()
            .map(|d| format!("{} ({} photos)", d.year(), by_day[d].len()))
            .collect::<Vec<_>>()
            .join(", ");
        let checked: Vec<_> = rows
            .iter()
            .filter_map(|d| peak(*d, &camera_days).map(|pass| (d, pass)))
            .collect();
        let camera_years: Vec<_> = checked
            .iter()
            .filter_map(|(d, pass)| pass.then_some(*d))
            .collect();
        let comparable = checked.len();
        let mut evidence=vec![ix.sentence(format!("Years and photo counts: {detail}. Each date cleared the local four-week and same-weekday baselines."),&sources)];
        if comparable > 0 {
            let retained: Sources = checked
                .iter()
                .flat_map(|(d, _)| camera_days[*d].iter().cloned())
                .collect();
            let counts = checked
                .iter()
                .map(|(d, _)| format!("{} ({})", d.year(), camera_days[*d].len()))
                .collect::<Vec<_>>()
                .join(", ");
            evidence.insert(0,ix.sentence(format!("With a recorded camera model and camera provenance, {} of {comparable} comparable years still clear both recalculated baselines ({n} peak years overall). Camera-backed counts by year: {counts}.",camera_years.len()),&retained));
        } else {
            evidence.push(ix.sentence("The available camera metadata gives insufficient coverage to repeat the baseline check.".into(),&sources));
        }
        evidence.extend(recurring_circle(ix, &dates, circles));
        evidence.extend(depth::recurrence(ix, &dates, &by_day));
        let mut finding = question(
            ComparisonSection::Calendar,
            "important_dates",
            vec![],
            format!("{dt} · recurring photography peak"),
            format!(
                "This calendar date was unusually active in {n} separately covered years. An annual occasion is worth considering."
            ),
            "The date could reflect holidays, trips, import artifacts or unrelated events. What the date commemorates, if anything, remains open.",
            55 + n.min(8) * 3,
            evidence,
        );
        finding.context["comparison"] = json!({"kind":"calendar_peak","years":dates.iter().map(|d| d.year()).collect::<BTreeSet<_>>()});
        out.push(finding);
    }
}
