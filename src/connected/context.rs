//! A deterministic, source-linked join of people, places and dated episodes.
//! No inferred role is fed back as independent evidence for another role.
use super::{Claim, Entity, date, guesses::Guess, id, new_claim, relationships};
use crate::{
    evidence, geography,
    grounding::Grounded,
    model::{Asset, Inventory},
    scouting::Person,
    store::Store,
};
use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-joint-context-1";
pub const VERSION_V2: &str = "atlas-joint-context-2";
const VENUE_RADIUS_KM: f64 = crate::metadata::FINE_GPS_RADIUS_KM;

#[derive(Default, Clone)]
pub(crate) struct Scene {
    pub verified: bool,
    pub blocked: bool,
    pub tags: BTreeSet<String>,
    pub scores: BTreeMap<String, u8>,
    pub negative: BTreeSet<String>,
}
fn scene(asset: &Asset, value: Option<&Value>) -> Scene {
    let Some(g) = value.and_then(|v| serde_json::from_value::<Grounded>(v.clone()).ok()) else {
        return Scene {
            blocked: asset.origin == "possible_screenshot",
            ..Default::default()
        };
    };
    let blocked = asset.origin == "possible_screenshot"
        || g.observation.medium != "photograph"
        || g.observation.layout != "single_scene";
    if blocked {
        return Scene {
            blocked: true,
            ..Default::default()
        };
    }
    let scores = crate::context_observation::signals(&g);
    let negative = g
        .observation
        .scene_context
        .as_ref()
        .into_iter()
        .flat_map(|c| &c.settings)
        .filter(|s| s.support == "negated")
        .flat_map(|s| match s.kind.as_str() {
            "residential_interior" => vec!["home"],
            "office_workspace" => vec!["work"],
            "classroom" => vec!["school", "study"],
            "campus" => vec!["college", "study"],
            "hospitality" => vec!["social"],
            _ => vec![],
        })
        .map(str::to_string)
        .collect();
    Scene {
        verified: true,
        blocked: false,
        tags: scores.keys().cloned().collect(),
        scores,
        negative,
    }
}

fn time_cadence(join: &Join, sources: &[String]) -> Value {
    use chrono::Timelike;
    let mut all = BTreeSet::new();
    let mut work = BTreeSet::new();
    let mut home = BTreeSet::new();
    for source in sources {
        let a = join.assets[source];
        if a.date_conflict {
            continue;
        }
        let times: BTreeSet<_> = a
            .metadata
            .values
            .iter()
            .filter(|v| v.field == "capture_local")
            .filter_map(|v| v.value.as_str())
            .filter_map(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
            .collect();
        if times.len() != 1 {
            continue;
        }
        let t = *times.first().unwrap();
        all.insert(t.date());
        if t.weekday().num_days_from_monday() < 5 && (9..18).contains(&t.hour()) {
            work.insert(t.date());
        }
        if t.weekday().num_days_from_monday() >= 5 || t.hour() >= 18 || t.hour() < 8 {
            home.insert(t.date());
        }
    }
    json!({"local_capture_dates":all.len(),"weekday_daytime_dates":work.len(),"evening_or_weekend_dates":home.len(),"work_support":all.len()>=6&&work.len()*3>=all.len()*2,"home_support":all.len()>=6&&home.len()*3>=all.len()*2,"meaning":"capture cadence, not time spent or proof of attendance; only unambiguous supplied local times"})
}

fn temporal_associations(
    join: &Join,
    inv: &Inventory,
    units: &crate::evidence_units::EvidenceUnits,
) -> BTreeMap<String, Value> {
    fn utc(a: &Asset) -> Option<i64> {
        if a.date_conflict {
            return None;
        }
        chrono::DateTime::parse_from_rfc3339(a.capture_utc.as_deref()?)
            .ok()
            .map(|t| t.timestamp())
    }
    fn camera(a: &Asset) -> BTreeSet<String> {
        a.metadata
            .values
            .iter()
            .filter(|v| v.field == "camera_model")
            .filter_map(|v| v.value.as_str())
            .map(str::to_string)
            .collect()
    }
    let anchors: Vec<_> = inv
        .assets
        .iter()
        .filter(|a| a.gps.is_some() && !a.gps_conflict && units.source_units.contains_key(&a.id))
        .filter_map(|a| Some((a, utc(a)?)))
        .collect();
    let mut result = BTreeMap::new();
    for a in &inv.assets {
        if a.gps.is_some() || a.gps_conflict || !join.scenes[&a.id].verified {
            continue;
        }
        let Some(t) = utc(a) else {
            continue;
        };
        let Some(people) = join.faces.get(&a.id) else {
            continue;
        };
        let cam = camera(a);
        let compatible: Vec<_> = anchors
            .iter()
            .filter(|(other, ot)| {
                (*ot - t).abs() <= 7200 && {
                    let oc = camera(other);
                    cam.is_empty() || oc.is_empty() || !cam.is_disjoint(&oc)
                }
            })
            .collect();
        let regions: BTreeSet<_> = compatible
            .iter()
            .map(|(a, _)| units.source_units[&a.id].region_id.clone())
            .collect();
        if regions.len() != 1 {
            continue;
        }
        let nearby: Vec<_> = compatible
            .into_iter()
            .filter(|(other, _)| {
                join.scenes[&other.id].verified
                    && join
                        .faces
                        .get(&other.id)
                        .is_some_and(|p| !p.is_disjoint(people))
            })
            .collect();
        if nearby.is_empty() {
            continue;
        }
        let support: Vec<_> = nearby.iter().map(|(a, _)| a.id.clone()).collect();
        result.insert(a.id.clone(),json!({"region_id":regions.first().unwrap(),"source_ids":support,"method":"possible episode association: supplied UTC within two hours, compatible camera metadata and a shared face identity","location_status":"inferred; not independent location or attendance evidence"}));
    }
    result
}

#[derive(Clone)]
struct Area {
    id: String,
    label: String,
    anchor: [f64; 2],
    sources: Vec<String>,
}
#[derive(Clone)]
struct Base {
    place: String,
    first: NaiveDate,
    last: NaiveDate,
    days: BTreeSet<NaiveDate>,
}
struct Join<'a> {
    assets: BTreeMap<String, &'a Asset>,
    scenes: BTreeMap<String, Scene>,
    faces: BTreeMap<String, BTreeSet<String>>,
    people: &'a [Person],
    groups: BTreeMap<String, String>,
}
impl Join<'_> {
    fn day(&self, s: &str) -> Option<NaiveDate> {
        let a = self.assets.get(s)?;
        (!a.date_conflict)
            .then(|| a.capture_day.as_deref().and_then(date))
            .flatten()
    }
    fn days(&self, sources: &[String]) -> BTreeSet<NaiveDate> {
        sources.iter().filter_map(|s| self.day(s)).collect()
    }
    fn tag_sources(&self, sources: &[String], tag: &str) -> Vec<String> {
        sources
            .iter()
            .filter(|s| self.scenes.get(*s).is_some_and(|c| c.tags.contains(tag)))
            .cloned()
            .collect()
    }
    fn independent_days(&self, sources: &[String]) -> usize {
        self.independent_dates(sources).len()
    }
    fn independent_dates(&self, sources: &[String]) -> BTreeSet<NaiveDate> {
        let mut seen = BTreeSet::new();
        let mut sorted = sources.to_vec();
        sorted.sort_by_key(|s| (self.day(s), s.clone()));
        sorted
            .iter()
            .filter(|s| seen.insert(self.groups.get(*s).unwrap_or(s)))
            .filter_map(|s| self.day(s))
            .collect()
    }
    fn presence(&self, sources: &[String], inferred: &BTreeSet<String>) -> Vec<Value> {
        let owners: BTreeSet<_> = self
            .people
            .iter()
            .filter(|p| p.owner)
            .map(|p| p.id.as_str())
            .collect();
        self.people.iter().filter_map(|p| {
            let ids: Vec<_> = sources.iter().filter(|s| !self.scenes.get(*s).is_some_and(|c| c.blocked) && self.faces.get(*s).is_some_and(|ids| ids.contains(&p.id))).cloned().collect();
            if ids.is_empty() { return None; }
            let verified: Vec<_> = ids.iter().filter(|s| self.scenes.get(*s).is_some_and(|c| c.verified) && !inferred.contains(*s)).cloned().collect();
            let together: Vec<_> = verified.iter().filter(|s| !p.owner && self.faces[*s].iter().any(|pid| owners.contains(pid.as_str()))).cloned().collect();
            let method = if !together.is_empty() { "Photographed with you" } else if !verified.is_empty() { "Photographed during this visit" } else if ids.iter().all(|s| inferred.contains(s)) { "Possible same-day association" } else { "Face match; scene not yet checked" };
            Some(json!({"person":p.id,"source_ids":ids,"verified_source_ids":verified,"with_owner_source_ids":together,"method":method,"strength":if !together.is_empty(){"moderate"}else{"low"},"observed_days":self.days(&ids).len()}))
        }).collect()
    }
}
fn examples(sources: &[String], dates: &BTreeMap<String, String>) -> Vec<String> {
    let mut ids = sources.to_vec();
    ids.sort_by_key(|s| (dates.get(s), s.clone()));
    let mut seen = BTreeSet::new();
    ids.retain(|s| seen.insert(dates.get(s).unwrap_or(s).clone()));
    if ids.is_empty() {
        return ids;
    }
    [0, ids.len() / 2, ids.len() - 1]
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|i| ids[i].clone())
        .collect()
}
pub(crate) fn guess(
    label: &str,
    strength: &str,
    reason: String,
    sources: &[String],
    dates: &BTreeMap<String, String>,
) -> Guess {
    Guess {
        label: label.into(),
        strength: strength.into(),
        reason,
        alternatives: vec![],
        evidence: json!({"method":VERSION,"probability_calibrated":false}),
        version: VERSION.into(),
        supporting_source_ids: examples(sources, dates),
    }
}
fn base_windows(
    area: &Area,
    join: &Join,
    all_days: &BTreeSet<NaiveDate>,
    local: bool,
) -> Vec<Base> {
    let real_sources: Vec<_> = area
        .sources
        .iter()
        .filter(|s| !join.scenes[*s].blocked)
        .cloned()
        .collect();
    let days = join.independent_dates(&real_sources);
    let months: BTreeSet<_> = days
        .iter()
        .map(|d| d.year() * 12 + d.month0() as i32)
        .collect();
    let mut result: Vec<Base> = vec![];
    for end in months {
        let inside = |d: &&NaiveDate| {
            let m = d.year() * 12 + d.month0() as i32;
            m >= end - 5 && m <= end
        };
        let selected: BTreeSet<_> = days.iter().filter(inside).copied().collect();
        let n = selected.len();
        if n < if local { 8 } else { 12 }
            || selected
                .iter()
                .map(|d| (d.year(), d.month()))
                .collect::<BTreeSet<_>>()
                .len()
                < 3
            || (*selected.last().unwrap() - *selected.first().unwrap()).num_days() < 60
            || (!local && n * 4 < all_days.iter().filter(inside).count())
        {
            continue;
        }
        let first = *selected.first().unwrap();
        let last = *selected.last().unwrap();
        // Overlapping qualifying windows join; separated residence periods do not.
        if let Some(previous) = result.last_mut().filter(|b| first <= b.last) {
            previous.last = last;
            previous.days.extend(selected);
        } else {
            result.push(Base {
                place: area.id.clone(),
                first,
                last,
                days: selected,
            });
        }
    }
    result
}

fn range(first: NaiveDate, last: NaiveDate) -> String {
    format!("{first} – {last}; observed dates, gaps unresolved")
}

/// Appends complete region/episode coverage and recurring fine-scale places.
pub fn add(
    store: &Store,
    inv: &Inventory,
    observations: &BTreeMap<String, Value>,
    people: &[Person],
    anchors: &[Value],
    entities: &mut Vec<Entity>,
    claims: &mut Vec<Claim>,
) -> Result<Value> {
    let reviewed = crate::workflow::pipeline::reviewed(store)?;
    let version = VERSION_V2;
    let units = crate::evidence_units::build(inv);
    let dates: BTreeMap<_, _> = inv
        .assets
        .iter()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| Some((a.id.clone(), a.capture_day.clone()?)))
        .collect();
    let geo = geography::analyze(inv);
    let areas: Vec<Area> = geo["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let anchor: [f64; 2] = serde_json::from_value(p["anchor"].clone()).unwrap();
            Area {
                id: p["id"].as_str().unwrap().into(),
                label: crate::localities::resolve(anchor[0], anchor[1])
                    .map(|p| p.label)
                    .unwrap_or_else(|| format!("Area near {:.2}, {:.2}", anchor[0], anchor[1])),
                anchor,
                sources: serde_json::from_value(p["assets"].clone()).unwrap(),
            }
        })
        .collect();
    let all_sources: Vec<_> = inv.assets.iter().map(|a| a.id.clone()).collect();
    let support = evidence::support(store, &all_sources, "capture")?;
    let mut groups = BTreeMap::new();
    for (i, g) in support["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for s in g["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            groups.insert(s.to_string(), i.to_string());
        }
    }
    let mut faces: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in people {
        for f in &p.faces {
            faces
                .entry(f.asset.clone())
                .or_default()
                .insert(p.id.clone());
        }
    }
    let join = Join {
        assets: inv.assets.iter().map(|a| (a.id.clone(), a)).collect(),
        scenes: inv
            .assets
            .iter()
            .map(|a| (a.id.clone(), scene(a, observations.get(&a.id))))
            .collect(),
        faces,
        people,
        groups,
    };
    let inferred_events = temporal_associations(&join, inv, &units);
    let all_days: BTreeSet<_> = areas.iter().flat_map(|a| join.days(&a.sources)).collect();
    let local = reviewed.then(|| {
        let labels: BTreeMap<_, _> = areas
            .iter()
            .map(|a| (a.id.as_str(), a.label.as_str()))
            .collect();
        let mut counts = BTreeMap::<String, usize>::new();
        geography::local_areas(inv, &geo, |source| join.scenes[source].blocked)
            .into_iter()
            .map(|a| {
                let n = counts.entry(a.region_id.clone()).or_default();
                *n += 1;
                Area {
                    id: a.id,
                    label: format!("{} · Local area {}", labels[a.region_id.as_str()], n),
                    anchor: a.anchor,
                    sources: a.assets,
                }
            })
            .collect::<Vec<_>>()
    });
    let base_areas = local.as_deref().unwrap_or(&areas);
    let base_by_id: BTreeMap<_, _> = base_areas.iter().map(|a| (a.id.as_str(), a)).collect();
    let region_by_source: BTreeMap<_, _> = areas
        .iter()
        .flat_map(|a| a.sources.iter().map(move |s| (s, a.id.as_str())))
        .collect();
    let bases: Vec<_> = base_areas
        .iter()
        .flat_map(|a| base_windows(a, &join, &all_days, reviewed))
        .collect();
    let mut venues = vec![];
    for area in &areas {
        entities.push(Entity {
            id: area.id.clone(),
            kind: "place".into(),
            label: area.label.clone(),
            owner: false,
            signature: id("area", (&area.anchor, &area.sources)),
        });
        let mut c = new_claim(
            "places",
            vec![area.id.clone()],
            area.label.clone(),
            format!(
                "{} capture dates in a geographic region. All visits remain available, including those whose purpose is unresolved.",
                join.days(&area.sources).len()
            ),
            "observed pattern",
            area.sources.clone(),
            &dates,
        );
        c.predicate = "observed_area".into();
        c.context = json!({"version":version,"kind":"region","place_id":area.id,"anchor":area.anchor,"people":join.presence(&area.sources,&BTreeSet::new()),"roles":[],"radius_km":25});
        c.attribution =
            "Geotagged captures; region boundaries and photographer attendance are uncertain"
                .into();
        claims.push(c);
        // Separate nearby recurring locations, without claiming address precision.
        let mut fine: Vec<Area> = {
            units
                .places
                .iter()
                .filter(|p| p.region_id == area.id)
                .map(|p| Area {
                    id: p.id.clone(),
                    label: String::new(),
                    anchor: p.anchor,
                    sources: p.source_ids.clone(),
                })
                .collect()
        };
        fine.sort_by_key(|v| (join.days(&v.sources).first().copied(), v.id.clone()));
        for (n, mut venue) in fine.into_iter().enumerate() {
            if join.independent_days(&venue.sources) < 1 {
                continue;
            }
            venue.label = format!("{} · Place {}", area.label, n + 1);
            entities.push(Entity {
                id: venue.id.clone(),
                kind: "place".into(),
                label: venue.label.clone(),
                owner: false,
                signature: id("venue-sources", (&venue.anchor, &venue.sources)),
            });
            let periods: Vec<Vec<String>> = {
                units
                    .places
                    .iter()
                    .find(|p| p.id == venue.id)
                    .unwrap()
                    .periods
                    .iter()
                    .map(|p| p.source_ids.clone())
                    .collect()
            };
            for sources in periods {
                let days = join.days(&sources);
                let first = *days.first().unwrap();
                let last = *days.last().unwrap();
                let mut role_sources = BTreeMap::new();
                for tag in ["work", "school", "college", "study", "home", "social"] {
                    role_sources.insert(tag, join.tag_sources(&sources, tag));
                }
                let count = |tag: &str| join.independent_days(&role_sources[tag]);
                let cadence = time_cadence(&join, &sources);
                let score = |tag: &str| {
                    let mut days = BTreeMap::<NaiveDate, u8>::new();
                    let mut ordered = sources.clone();
                    ordered.sort_by_key(|s| (join.day(s), s.clone()));
                    let mut seen = BTreeSet::new();
                    for s in &ordered {
                        if !seen.insert(join.groups.get(s).unwrap_or(s)) {
                            continue;
                        }
                        if let Some(d) = join.day(s) {
                            let value = join.scenes[s].scores.get(tag).copied().unwrap_or(0);
                            days.entry(d)
                                .and_modify(|v| *v = (*v).max(value))
                                .or_insert(value);
                        }
                    }
                    days.values().map(|v| *v as usize).sum::<usize>()
                };
                let negative = |tag: &str| {
                    join.independent_days(
                        &sources
                            .iter()
                            .filter(|s| join.scenes[*s].negative.contains(tag))
                            .cloned()
                            .collect::<Vec<_>>(),
                    )
                };
                let member_context:Vec<_>=anchors.iter().filter_map(|a| {
                    let sources:Vec<_>=sources.iter().filter(|s|join.scenes[*s].verified&&join.faces.get(*s).is_some_and(|ps|ps.contains(a["left"].as_str().unwrap())&&ps.contains(a["right"].as_str().unwrap()))).filter(|s|join.day(s).is_some_and(|d|a["first"].as_str().and_then(date).is_none_or(|first|d>=first)&&a["last"].as_str().and_then(date).is_none_or(|last|d<=last))).cloned().collect();
                    (join.independent_days(&sources)>=2).then(||json!({"tag":a["tag"],"review_seq":a["review_seq"],"source_ids":sources}))
                }).collect();
                let mut candidates = vec![];
                for (tag, label) in [
                    ("work", "Likely office / workplace"),
                    ("college", "Likely college / university"),
                    ("school", "Likely school"),
                    ("home", "Likely home / residential place"),
                    ("social", "Likely social venue"),
                ] {
                    let supported = {
                        count(tag) > 0
                            && negative(tag) < count(tag)
                            && (score(tag) >= 2
                                || member_context.iter().any(|a| a["tag"] == tag)
                                || (tag == "home" && cadence["home_support"] == true)
                                || (tag == "work" && cadence["work_support"] == true))
                    };
                    if supported {
                        candidates.push((count(tag), tag, label));
                    }
                }
                candidates.sort_by(|a, b| score(b.1).cmp(&score(a.1)).then(a.1.cmp(b.1)));
                let default_reason = format!(
                    "Repeated on {} capture dates within about 250 m during this period. The available context does not identify its function.",
                    days.len()
                );
                let tied = candidates.len() > 1 && score(candidates[0].1) == score(candidates[1].1);
                let (role, why, role_ids) = if tied {
                    ("Possible mixed-use place", "Equally supported setting candidates remain alternatives; no arbitrary winner is chosen.".into(), candidates.iter().flat_map(|(_,t,_)|role_sources[*t].clone()).collect::<BTreeSet<_>>().into_iter().collect())
                } else if let Some((n, tag, label)) = candidates.first() {
                    (
                        *label,
                        format!(
                            "{n} independent capture dates have saved {} context at this recurring location.",
                            tag
                        ),
                        role_sources[*tag].clone(),
                    )
                } else {
                    (
                        "Recurring place · role unresolved",
                        default_reason,
                        sources.clone(),
                    )
                };
                let mut c = new_claim(
                    "venues",
                    vec![venue.id.clone()],
                    venue.label.clone(),
                    format!(
                        "{} dates; 250 m candidate grouping. GPS accuracy is not known for every source; this is not a building or address boundary.",
                        days.len()
                    ),
                    "proposed interpretation",
                    sources.clone(),
                    &dates,
                );
                c.predicate = "venue_period".into();
                c.period = range(first, last);
                let role = if !tied
                    && candidates
                        .first()
                        .is_some_and(|(n, t, _)| *n < 2 || score(t) < 4 || negative(t) > 0)
                {
                    role.replacen("Likely", "Possible", 1)
                } else {
                    role.to_string()
                };
                c.best_guess = Some(guess(&role, "low", why, &role_ids, &dates));
                c.context = json!({"version":version,"kind":"venue","place_id":venue.id,"parent_place_id":area.id,"anchor":venue.anchor,"first":first.to_string(),"last":last.to_string(),"people":join.presence(&sources,&BTreeSet::new()),"roles":candidates.iter().map(|(n,tag,label)|json!({"role":tag,"label":label,"days":n,"source_ids":role_sources[*tag]})).collect::<Vec<_>>(),"scene_sources":role_sources,"radius_km":VENUE_RADIUS_KM});
                c.context["participant_context"] = json!(member_context);
                c.context["capture_cadence"] = cadence;
                c.context["role_scores"]=json!(candidates.iter().map(|(_,t,_)|json!({"role":t,"score":score(t),"source_ids":role_sources[*t],"negative_dates":negative(t)})).collect::<Vec<_>>());
                c.context["role_tie"] = json!(tied);

                if candidates.first().is_some_and(|(n, _, _)| *n == 1)
                    && let Some(best) = &mut c.best_guess
                {
                    if member_context.is_empty() {
                        best.reason.push_str(" Only one checked date supports this setting; more independent dates are needed to strengthen the role hypothesis.");
                    } else {
                        best.reason.push_str(" This is supported by repeated shared photos of people whose relationship you supplied; it remains a venue-role hypothesis.");
                    }
                }
                c.attribution="Recurring GPS cluster and saved scene descriptions; historical role hypothesis".into();
                c.alternatives = candidates
                    .iter()
                    .skip(1)
                    .take(2)
                    .map(|(days, _, label)| {
                        format!(
                            "{} also fits the photos from {days} independent capture dates.",
                            label.replacen("Likely", "Possible", 1)
                        )
                    })
                    .collect();
                c.alternatives.push("Another person's home, workplace or institution could account for repeated visits.".into());
                relationships::apply_place_review(store, entities, &mut c)?;
                venues.push(c);
            }
        }
    }
    for b in &bases {
        let area = base_areas.iter().find(|a| a.id == b.place).unwrap();
        if reviewed && !entities.iter().any(|e| e.id == area.id) {
            entities.push(Entity {
                id: area.id.clone(),
                kind: "place".into(),
                label: area.label.clone(),
                owner: false,
                signature: id("base-sources", (&area.anchor, &area.sources)),
            });
        }
        let sources: Vec<_> = area
            .sources
            .iter()
            .filter(|s| join.day(s).is_some_and(|d| d >= b.first && d <= b.last))
            .cloned()
            .collect();
        let other = bases
            .iter()
            .filter(|o| o.place != b.place)
            .map(|o| {
                o.days
                    .iter()
                    .filter(|d| **d >= b.first && **d <= b.last)
                    .count()
            })
            .max()
            .unwrap_or(0);
        let dominant = b.days.len() > other;
        let mut c = new_claim(
            "places",
            vec![b.place.clone()],
            area.label.clone(),
            format!(
                "{} recurring capture dates across qualifying historical windows. Radius: {} km.",
                b.days.len(),
                if reviewed { 2 } else { 25 }
            ),
            "proposed interpretation",
            sources.clone(),
            &dates,
        );
        c.predicate = "base_area_candidate".into();
        c.period = format!(
            "{} – {}; historical window, not a current address",
            b.first, b.last
        );
        c.best_guess = Some(guess(
            if dominant {
                "Likely primary base area"
            } else {
                "Likely secondary base"
            },
            "low",
            format!(
                "{} capture dates in this historical base period; the strongest other base has {other} dates in the same interval.",
                b.days.len()
            ),
            &sources,
            &dates,
        ));
        c.context = json!({"version":version,"kind":"base","place_id":b.place,"anchor":area.anchor,"first":b.first.to_string(),"last":b.last.to_string(),"people":join.presence(&sources,&BTreeSet::new()),"roles":[],"radius_km":if reviewed {2} else {25}});
        c.attribution =
            "Historical capture recurrence, not continuous residence or owner attendance".into();
        c.alternatives=vec!["A frequently photographed workplace or another photographer's base can look like home.".into()];
        relationships::apply_place_review(store, entities, &mut c)?;
        claims.push(c);
    }
    let mut episode_count = 0;
    let mut trip_count = 0;
    let mut with_people = 0;
    let mut with_companions = 0;
    for p in geo["periods"].as_array().unwrap() {
        let place = p["place_id"].as_str().unwrap();
        let area = areas.iter().find(|a| a.id == place).unwrap();
        let first = date(p["first_observed"].as_str().unwrap()).unwrap();
        let last = date(p["last_observed"].as_str().unwrap()).unwrap();
        let destination: Vec<String> = serde_json::from_value(p["assets"].clone()).unwrap();
        let dest_days = join.days(&destination);
        let region_match = |base: &Base| {
            if reviewed {
                base_by_id[base.place.as_str()]
                    .sources
                    .first()
                    .is_some_and(|s| region_by_source.get(s) == Some(&place))
            } else {
                base.place == place
            }
        };
        let bounds = |base: &Base| {
            if reviewed {
                let b = base_by_id[base.place.as_str()];
                let at_base: BTreeSet<_> = b.sources.iter().collect();
                join.days(
                    &destination
                        .iter()
                        .filter(|s| at_base.contains(s))
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            } else {
                dest_days.clone()
            }
        };
        let at_base = !dest_days.is_empty()
            && bases.iter().any(|b| {
                region_match(b)
                    && bounds(b)
                        .iter()
                        .filter(|d| **d >= b.first && **d <= b.last)
                        .count()
                        * 2
                        >= dest_days.len()
            });
        let mut origins: Vec<_> = bases
            .iter()
            .filter(|b| !region_match(b))
            .filter_map(|b| {
                let a = base_by_id[b.place.as_str()];
                let distance = geography::distance_km(a.anchor, area.anchor);
                if distance < 20. {
                    return None;
                }
                let before = b
                    .days
                    .iter()
                    .rev()
                    .find(|d| **d < first)
                    .copied()
                    .filter(|d| (first - *d).num_days() <= 30);
                let after = b
                    .days
                    .iter()
                    .find(|d| **d > last)
                    .copied()
                    .filter(|d| (*d - last).num_days() <= 30);
                let overlapping = b.days.range(first..=last).next().is_some();
                let gap = if b.last < first {
                    (first - b.last).num_days()
                } else if b.first > last {
                    (b.first - last).num_days()
                } else {
                    0
                };
                (gap <= 183).then_some((b, distance, before, after, overlapping, gap))
            })
            .collect();
        origins.sort_by_key(|(b, _, before, after, overlap, gap)| {
            (
                *overlap,
                std::cmp::Reverse(usize::from(before.is_some()) + usize::from(after.is_some())),
                *gap,
                b.place.clone(),
            )
        });
        let origin = origins.first();
        let span = (last - first).num_days();
        let returning = bases.iter().any(|b| region_match(b) && b.last < first);
        let (label, strength, reason, trip) = if at_base {
            (
                "Observed at a historical base",
                "low",
                "Capture dates overlap a recurring base period. Individual venues and attendance remain separate.",
                false,
            )
        } else if let Some((_, distance, before, after, overlap, _)) = origin {
            if *overlap {
                (
                    "Visit · travelers unresolved",
                    "low",
                    "Another base also has captures during this period; different photographers or separate visits are plausible.",
                    false,
                )
            } else if span > 30 {
                (
                    "Possible extended stay or move",
                    "low",
                    "A long observed period away from a historical base; continuous presence and relocation are unresolved.",
                    true,
                )
            } else if returning {
                (
                    "Likely return visit",
                    "low",
                    "This area was a base in an earlier period and now appears away from another historical base.",
                    true,
                )
            } else if *distance < 100. {
                (
                    "Likely nearby trip / outing",
                    "low",
                    "A short observed period away from a historical base; nearby outings are retained.",
                    true,
                )
            } else if before.is_some() && after.is_some() {
                (
                    "Likely trip",
                    "moderate",
                    "A short destination period with base captures before and after within 30 days.",
                    true,
                )
            } else {
                (
                    "Possible trip",
                    "low",
                    "An observed destination away from a historical base; one or both travel bookends are missing.",
                    true,
                )
            }
        } else {
            (
                "Observed visit · purpose unresolved",
                "low",
                "These capture dates are retained even though no time-relevant base can be identified.",
                false,
            )
        };
        let mut sources = destination.clone();
        let mut linked = BTreeSet::new();
        // Same date alone is insufficient: require a shared archive, a known
        // single-scene photo, a matched person, and only one GPS region that day.
        for a in &inv.assets {
            if inferred_events.get(&a.id).is_some_and(|association| {
                association["region_id"] == place
                    && association["source_ids"].as_array().is_some_and(|ss| {
                        ss.iter().any(|s| {
                            s.as_str()
                                .is_some_and(|s| destination.iter().any(|d| d == s))
                        })
                    })
            }) {
                sources.push(a.id.clone());
                linked.insert(a.id.clone());
            }
        }
        sources.sort();
        sources.dedup();
        let presence = join.presence(&sources, &linked);
        let mut origin_sources = vec![];
        if let Some((base, _, before, after, _, _)) = origin
            && let Some(area) = base_by_id.get(base.place.as_str())
        {
            for day in [before, after].into_iter().flatten() {
                if let Some(s) = area.sources.iter().find(|s| join.day(s) == Some(*day)) {
                    origin_sources.push(s.clone());
                }
            }
        }
        sources.extend(origin_sources.clone());
        sources.sort();
        sources.dedup();
        let named: BTreeSet<_> = people
            .iter()
            .filter(|p| p.label.is_some() || p.owner)
            .map(|p| p.id.as_str())
            .collect();
        if presence
            .iter()
            .any(|p| named.contains(p["person"].as_str().unwrap()))
        {
            with_people += 1;
        }
        if presence
            .iter()
            .any(|p| !p["with_owner_source_ids"].as_array().unwrap().is_empty())
        {
            with_companions += 1;
        }
        let mut subjects = vec![place.into()];
        subjects.extend(
            presence
                .iter()
                .map(|p| p["person"].as_str().unwrap().to_string()),
        );
        let mut c = new_claim(
            if trip { "life_events" } else { "visits" },
            subjects,
            area.label.clone(),
            format!(
                "{} destination capture dates; {} additional non-GPS sources tentatively associated. Travel boundaries and continuous presence are unresolved.",
                dest_days.len(),
                linked.len()
            ),
            "proposed interpretation",
            sources.clone(),
            &dates,
        );
        c.predicate = if trip {
            "trip_candidate"
        } else {
            "observed_visit"
        }
        .into();
        c.period = format!("Destination observed {first} – {last}");
        c.best_guess = Some(guess(label, strength, reason.into(), &destination, &dates));
        c.context = json!({"version":version,"kind":"visit","place_id":place,"anchor":area.anchor,"first":first.to_string(),"last":last.to_string(),"people":presence,"roles":[],"destination_source_ids":destination,"associated_source_ids":linked,"origin_place":origin.map(|o| &o.0.place),"base_before":origin.and_then(|o| o.2).map(|d| d.to_string()),"base_after":origin.and_then(|o| o.3).map(|d| d.to_string()),"distance_km":origin.map(|o| o.1.round()),"at_historical_base":at_base});
        c.context["episode_associations"] = json!(
            linked
                .iter()
                .filter_map(|s| inferred_events
                    .get(s)
                    .map(|v| json!({"source":s,"association":v})))
                .collect::<Vec<_>>()
        );
        c.context["origin_source_ids"] = json!(origin_sources);
        c.attribution="Capture locations joined to reviewed faces. Same-episode association is weaker than a shared photograph; the library owner need not be present.".into();
        c.alternatives=vec!["Shared or imported media may represent different photographers. A face match or same-date association can be wrong.".into()];
        claims.push(c);
        episode_count += 1;
        if trip {
            trip_count += 1;
        }
    }
    let venue_periods = venues.len();
    add_contextual_relationships(&join, &venues, claims, &dates, reviewed);
    claims.extend(venues);
    Ok(
        json!({"version":version,"regions":areas.len(),"observed_periods":episode_count,"represented_periods":episode_count,"base_periods":bases.len(),"venue_periods":venue_periods,"trip_or_stay_candidates":trip_count,"visits_with_named_people":with_people,"visits_photographed_with_owner":with_companions,"geotagged_assets":geo["eligible_assets"],"spatial_parameters":{"region_radius_km":25,"venue_radius_km":VENUE_RADIUS_KM,"gps_accuracy":"unknown where not supplied"},"role_reasoning":"deterministic saved-source joins; guessed roles never count as independent support"}),
    )
}

fn add_contextual_relationships(
    join: &Join,
    venues: &[Claim],
    claims: &mut Vec<Claim>,
    dates: &BTreeMap<String, String>,
    named_only: bool,
) {
    let named: Vec<_> = join
        .people
        .iter()
        .filter(|p| if named_only { p.label.is_some() } else { true })
        .collect();
    let pairs: Vec<_> = {
        let indices: BTreeMap<_, _> = named
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        let mut groups: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        for (source, people) in &join.faces {
            for person in people {
                if let Some(&i) = indices.get(person.as_str()) {
                    groups
                        .entry(format!("source:{source}"))
                        .or_default()
                        .insert(i);
                }
            }
        }
        for venue in venues {
            for source in &venue.source_ids {
                if !join.scenes[source].verified {
                    continue;
                }
                let Some(day) = join.day(source) else {
                    continue;
                };
                for person in join.faces.get(source).into_iter().flatten() {
                    if let Some(&i) = indices.get(person.as_str()) {
                        groups
                            .entry(format!("{}:{day}", venue.id))
                            .or_default()
                            .insert(i);
                    }
                }
            }
        }
        let mut pairs = BTreeSet::new();
        for ids in groups.values() {
            let ids: Vec<_> = ids.iter().copied().collect();
            for (i, a) in ids.iter().enumerate() {
                for b in &ids[i + 1..] {
                    pairs.insert((*a, *b));
                }
            }
        }
        pairs.into_iter().collect()
    };
    for (i, j) in pairs {
        let left = named[i];
        let right = named[j];
        let mut roles = vec![];
        let mut all_sources = BTreeSet::new();
        for venue in venues {
            let mut together_days = BTreeSet::new();
            let mut pair_sources = vec![];
            let left_days: BTreeSet<_> = venue
                .source_ids
                .iter()
                .filter(|s| {
                    join.scenes[*s].verified
                        && join.faces.get(*s).is_some_and(|p| p.contains(&left.id))
                })
                .filter_map(|s| join.day(s))
                .collect();
            let right_days: BTreeSet<_> = venue
                .source_ids
                .iter()
                .filter(|s| {
                    join.scenes[*s].verified
                        && join.faces.get(*s).is_some_and(|p| p.contains(&right.id))
                })
                .filter_map(|s| join.day(s))
                .collect();
            together_days.extend(left_days.intersection(&right_days).copied());
            // A calendar day at a venue is not a shared event. V2 requires
            // a shared source or two supplied UTC timestamps within 2h.
            let mut bounded_sources = BTreeSet::new();
            let left_ids: Vec<_> = venue
                .source_ids
                .iter()
                .filter(|s| {
                    join.scenes[*s].verified
                        && join.faces.get(*s).is_some_and(|p| p.contains(&left.id))
                })
                .collect();
            let right_ids: Vec<_> = venue
                .source_ids
                .iter()
                .filter(|s| {
                    join.scenes[*s].verified
                        && join.faces.get(*s).is_some_and(|p| p.contains(&right.id))
                })
                .collect();
            together_days.clear();
            for a in &left_ids {
                for b in &right_ids {
                    let utc = |id: &str| {
                        join.assets
                            .get(id)
                            .filter(|a| !a.date_conflict)
                            .and_then(|a| a.capture_utc.as_deref())
                            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    };
                    let near = *a == *b
                        || utc(a)
                            .zip(utc(b))
                            .is_some_and(|(a, b)| (a.timestamp() - b.timestamp()).abs() <= 7200);
                    if near && join.day(a).is_some() && join.day(a) == join.day(b) {
                        together_days.insert(join.day(a).unwrap());
                        bounded_sources.insert((*a).clone());
                        bounded_sources.insert((*b).clone());
                    }
                }
            }
            for s in &venue.source_ids {
                if join.scenes[s].verified
                    && bounded_sources.contains(s)
                    && join.day(s).is_some_and(|d| together_days.contains(&d))
                    && join
                        .faces
                        .get(s)
                        .is_some_and(|p| p.contains(&left.id) || p.contains(&right.id))
                {
                    pair_sources.push(s.clone());
                }
            }
            let minimum = 1;
            if together_days.len() < minimum || join.independent_days(&pair_sources) < minimum {
                continue;
            }
            for (tag, label) in [
                ("work", "Work connection"),
                ("school", "School connection"),
                ("college", "College connection"),
                ("study", "Study connection"),
                ("social", "Social connection"),
            ] {
                let mut context_ids = venue.context["scene_sources"][tag]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|s| join.day(s).is_some_and(|d| together_days.contains(&d)))
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                let participant_role =
                    venue.context["participant_role"]["role"].as_str() == Some(tag);
                if participant_role {
                    context_ids.extend(pair_sources.clone());
                    context_ids.sort();
                    context_ids.dedup();
                }
                if join.independent_days(&context_ids) < minimum
                    || (together_days.len() == 1
                        && !participant_role
                        && !context_ids
                            .iter()
                            .any(|s| join.scenes[s].scores.get(tag) == Some(&2)))
                {
                    continue;
                }
                let sources = pair_sources
                    .iter()
                    .chain(context_ids.iter())
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                let support_days = {
                    join.independent_days(&pair_sources)
                        .min(join.independent_days(&context_ids))
                };
                roles.push(json!({"role":tag,"label":label,"period":venue.period,"source_ids":sources,"place_id":venue.context["place_id"],"days":support_days,"participant_place_review":if participant_role{venue.context["participant_role"]["review_seq"].clone()}else{Value::Null}}));
                all_sources.extend(sources);
            }
        }
        let travel_sources: Vec<String> = {
            claims
                .iter()
                .filter(|c| c.predicate == "trip_candidate")
                .flat_map(|c| {
                    c.context["destination_source_ids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                })
                .filter_map(Value::as_str)
                .filter(|s| {
                    join.scenes[*s].verified
                        && join
                            .faces
                            .get(*s)
                            .is_some_and(|p| p.contains(&left.id) && p.contains(&right.id))
                })
                .map(str::to_string)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        if !travel_sources.is_empty() {
            all_sources.extend(travel_sources.clone());
            roles.push(json!({"role":"travel","label":"Travel companions","source_ids":travel_sources,"period":super::period(&travel_sources,dates),"days":join.independent_days(&travel_sources)}));
        }
        if roles.is_empty() {
            continue;
        }
        let has = |tag: &str| roles.iter().any(|r| r["role"] == tag);
        let label = if has("college") && has("work") {
            "Likely college and work connection"
        } else if has("school") && has("work") {
            "Likely school and work connection"
        } else if has("college") {
            if has("social") {
                "Likely college friends"
            } else {
                "Likely college peers"
            }
        } else if has("school") {
            if has("social") {
                "Likely school friends"
            } else {
                "Likely school peers"
            }
        } else if has("study") {
            "Likely study peers"
        } else if has("work") {
            if has("social") {
                "Likely work friends"
            } else {
                "Likely colleagues"
            }
        } else if has("travel") {
            "Likely travel companions"
        } else {
            "Likely friends"
        };
        let label = if roles.iter().all(|r| r["days"].as_u64().unwrap_or(1) < 2) {
            label.replacen("Likely", "Possible", 1)
        } else {
            label.to_string()
        };
        let found = claims.iter().position(|c| {
            c.domain == "relationships"
                && c.fact_ids.is_empty()
                && c.subjects.contains(&left.id)
                && c.subjects.contains(&right.id)
        });
        let c = if let Some(index) = found {
            &mut claims[index]
        } else {
            claims.push(new_claim(
                "relationships",
                vec![left.id.clone(), right.id.clone()],
                format!(
                    "{} & {}",
                    left.label.as_deref().unwrap_or(if left.owner {
                        "You"
                    } else {
                        "Unnamed person"
                    }),
                    right.label.as_deref().unwrap_or("Unnamed person")
                ),
                String::new(),
                "proposed interpretation",
                vec![],
                dates,
            ));
            claims.last_mut().unwrap()
        };
        all_sources.extend(c.source_ids.clone());
        c.source_ids = all_sources.into_iter().collect();
        c.predicate = "contextual_relationship".into();
        c.period = super::period(&c.source_ids, dates);
        c.detail="Shared dated venue and travel contexts. These are contextual roles; a shared institution alone does not establish friendship, employment or enrollment.".into();
        c.context = json!({"version":VERSION_V2,"kind":"relationship","roles":roles,"people":[],"dependency_policy":"Original capture and scene evidence only. Guessed venue/relationship roles do not confirm one another."});
        let mut by_role = BTreeMap::<&str, u64>::new();
        for role in &roles {
            if let (Some(kind), Some(days)) = (role["role"].as_str(), role["days"].as_u64()) {
                by_role
                    .entry(kind)
                    .and_modify(|total| *total = (*total).max(days))
                    .or_insert(days);
            }
        }
        let support = by_role
            .into_iter()
            .filter(|(_, days)| *days > 0)
            .map(|(kind, days)| {
                format!(
                    "{kind} evidence on {days} independent {}",
                    if days == 1 { "date" } else { "dates" }
                )
            })
            .collect::<Vec<_>>();
        let why = if support.is_empty() {
            "Shared photos provide recurring context for this pair.".into()
        } else {
            format!("Their shared photos show {}.", support.join(", "))
        };
        c.best_guess = Some(guess(&label, "low", why, &c.source_ids, dates));
        c.alternatives = vec![
            if has("work") && has("social") {
                "They could be colleagues who attend the same group events."
            } else if (has("school") || has("college") || has("study")) && has("social") {
                "They could be classmates who attend the same group events."
            } else if has("travel") {
                "They could have met at the destination or attended the same event there."
            } else {
                "They could be peers or visitors who share the same setting."
            }
            .into(),
        ];
        c.attribution = "Reviewed identities joined to saved scene and location evidence".into();
    }
}
