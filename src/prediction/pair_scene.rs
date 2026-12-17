//! Guess-first relationship cue: show the model a few photos cropped to the
//! owner and one named person, ask a short left/right question about each, and
//! combine the answers into one role guess per person.
//!
//! Numeric face boxes in a whole group photo are unreliable for a small local
//! model: it describes the wrong person. A crop bounded by the two faces lets
//! the question say "the person nearest the left edge" instead. The result is
//! a guess, never a cited fact; it never blocks publication.
use super::{index::EvidenceIndex, relationship_scene, relationships, types::Predicate, *};
use crate::{inventory, model::Progress, scouting::Face, store::Store, worker::Worker};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

pub const VERSION: &str = relationships::PAIR_SCENE;
const KEY: &str = "dossier_pair_scenes";
/// Answers a role needs before the pair-photo guess decides it.
const MIN_ANSWERS: usize = 2;
/// Median life-stage steps (baby, child, teen, young adult, middle adult,
/// older adult) that rule out a partner guess for a pair.
pub const GENERATION_GAP: i64 = 2;
/// Median life-stage steps at which a "siblings" reading is taken as the
/// model mistaking a parent and child (a middle adult with a child, a young
/// adult with a baby). Siblings a few stages apart stay siblings. Untuned.
const SIBLING_GAP: i64 = 3;
const OUTPUT_TOKENS: usize = 200;
/// Floor of the time allowed for one request; a machine measured slower
/// gets up to four times as long (`visual::paced_deadline`).
const REQUEST_SECONDS: u64 = 120;
/// Time allowed per pair photo asked, at the `REQUEST_SECONDS` floor: in
/// testing each took about 19 s, with room to spare. The step's allowance is
/// this times the photos it asks, scaled like the request deadline, so asking
/// more people does not cut it short (a fixed 15 minutes once ran out).
const SECONDS_PER_PHOTO: u64 = 22;
/// A worker that cannot answer (for example one without image cropping) fails
/// every request the same way; stop instead of reloading the model each time.
const MAX_CONSECUTIVE_FAILURES: usize = 2;
const STAGES: [&str; 6] = [
    "baby",
    "child",
    "teen",
    "young_adult",
    "middle_adult",
    "older_adult",
];
const RELATIONS: [&str; 8] = [
    "parent_and_child",
    "couple",
    "siblings",
    "grandparent_and_grandchild",
    "friends",
    "colleagues",
    "other_relatives",
    "unclear",
];
const PROMPT: &str = "This photo was cropped around two people from one person's photo library: \
the person nearest the LEFT edge and the person nearest the RIGHT edge. Their faces are outlined \
in yellow and tagged L and R. Ignore anyone else. \
Never identify anyone from memory or give names.\n\
For each of the two, estimate the visible life stage. Say which of the two looks older, or \
similar_age when they look within about ten years of each other. Describe in a few words how \
the two visibly interact (touch, closeness, pose). Then give your best guess of how the two are \
related, judging by the age gap, closeness and setting. Commit to the most likely answer; use \
unclear only when one of them cannot be seen.\nReturn only the JSON object.";

/// One answered photo of the owner with one named person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub other: String,
    pub source: String,
    /// Fingerprint of everything the request was built from.
    pub input: String,
    pub owner_stage: String,
    pub other_stage: String,
    /// "owner", "other" or "similar".
    pub older: String,
    pub relation: String,
    pub interaction: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    version: String,
    owner: String,
    rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    other: String,
    source: String,
    input: String,
    crop: [f64; 4],
    owner_left: bool,
    /// Face boxes of the left and right person, in whole-image coordinates.
    marks: [[f64; 4]; 2],
}

/// The role guessed for one named person, from the owner's side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub predicate: Predicate,
    /// Only meaningful for `ParentOf`: the named person is the owner's parent.
    pub other_is_parent: bool,
}

/// A usable face box: four finite numbers, positive size, starting inside
/// the photo. Anything else would be refused as an image mark by the worker.
fn boxed(face: &Face) -> bool {
    let b = &face.box_normalized;
    b.len() == 4
        && b.iter().all(|n| n.is_finite())
        && b[2] > 0.0
        && b[3] > 0.0
        && (0.0..1.0).contains(&b[0])
        && (0.0..1.0).contains(&b[1])
}

/// Only called on faces that passed `boxed`.
fn centre(face: &Face) -> f64 {
    face.box_normalized[0] + face.box_normalized[2] / 2.0
}

/// Only called on faces that passed `boxed`.
fn face_box(face: &Face) -> [f64; 4] {
    let b = &face.box_normalized;
    [b[0], b[1], b[2], b[3]].map(|n| n.clamp(0.0, 1.0))
}

/// Region bounded by the two faces, with room for hair and upper body.
fn crop(a: &Face, b: &Face) -> Option<[f64; 4]> {
    if !boxed(a) || !boxed(b) {
        return None;
    }
    let (a, b) = (&a.box_normalized, &b.box_normalized);
    let (width, height) = (a[2].max(b[2]), a[3].max(b[3]));
    let left = (a[0].min(b[0]) - 0.3 * width).max(0.0);
    let right = ((a[0] + a[2]).max(b[0] + b[2]) + 0.3 * width).min(1.0);
    let top = (a[1].min(b[1]) - 0.6 * height).max(0.0);
    let bottom = ((a[1] + a[3]).max(b[1] + b[3]) + 3.5 * height).min(1.0);
    (right - left > 0.02 && bottom - top > 0.02).then_some([left, top, right - left, bottom - top])
}

/// One named person and their askable photos, in asking order.
type Photos = (String, Vec<Target>);

/// Every usable photo of the owner with each named person, people with the
/// most shared photos first and each person's photos in asking order. A saved
/// answer stays valid while its photo is anywhere in this list, so newly
/// analysed photos do not retire answers already given.
fn eligible(store: &Store, index: &EvidenceIndex) -> Result<(Option<SubjectRef>, Vec<Photos>)> {
    let Some(scope) = index.scope.as_ref() else {
        return Ok((None, vec![]));
    };
    let Some(owner) = scope.owner.as_ref() else {
        return Ok((None, vec![]));
    };
    let rows = relationship_scene::observed_originals(store)?;
    let by_source = relationship_scene::faces_with_owner(store, index, owner, &rows)?;
    let mut shared = BTreeMap::<&String, Vec<&String>>::new();
    for (source, faces) in &by_source {
        let Some(mine) = faces.get(&owner.id).filter(|face| boxed(face)) else {
            continue;
        };
        for (id, face) in faces {
            // Left and right must be unambiguous.
            if id != &owner.id
                && scope.named_subject_ids.contains(id)
                && boxed(face)
                && (centre(mine) - centre(face)).abs()
                    >= 0.6 * mine.box_normalized[2].max(face.box_normalized[2])
                && crop(mine, face).is_some()
            {
                shared.entry(id).or_default().push(source);
            }
        }
    }
    let mut people: Vec<_> = shared.into_iter().collect();
    // The analysed sample holds only a few photos a person, so rank by the
    // photos each person shares with the owner across the scanned library,
    // then by the analysed ones.
    let empty = BTreeSet::new();
    let own = index.appearances.get(&owner.id).unwrap_or(&empty);
    let in_library = |id: &String| {
        index
            .appearances
            .get(id)
            .map_or(0, |photos| photos.intersection(own).count())
    };
    people.sort_by_cached_key(|(id, sources)| {
        (
            std::cmp::Reverse(in_library(id)),
            std::cmp::Reverse(sources.len()),
            (*id).clone(),
        )
    });
    let mut out = vec![];
    for (other, mut sources) in people {
        // Fewer people in the photo, then larger faces: the easiest crops first.
        sources.sort_by(|a, b| {
            let size = |s: &String| by_source[s][other].box_normalized[2];
            by_source[*a]
                .len()
                .cmp(&by_source[*b].len())
                .then(size(b).total_cmp(&size(a)))
                .then(a.cmp(b))
        });
        // One photo per day first, so a single burst cannot decide the role.
        let mut days = BTreeSet::new();
        let (first, rest): (Vec<_>, Vec<_>) = sources.into_iter().partition(|source| {
            index
                .sources
                .get(*source)
                .and_then(|a| a.capture_day.clone())
                .is_none_or(|day| days.insert(day))
        });
        let mut targets = vec![];
        for source in first.into_iter().chain(rest) {
            let (mine, theirs) = (&by_source[source][&owner.id], &by_source[source][other]);
            let crop = crop(mine, theirs).context("Missing pair crop")?;
            targets.push(Target {
                other: other.clone(),
                source: source.clone(),
                input: fingerprint(&json!([
                    VERSION, PROMPT, STAGES, RELATIONS, source, other, mine.id, theirs.id, crop
                ]))?,
                crop,
                owner_left: centre(mine) < centre(theirs),
                marks: {
                    let (left, right) = if centre(mine) < centre(theirs) {
                        (mine, theirs)
                    } else {
                        (theirs, mine)
                    };
                    [face_box(left), face_box(right)]
                },
            });
        }
        out.push((other.clone(), targets));
    }
    Ok((Some(owner.clone()), out))
}

fn request(id: &str, image: &Path, crop: [f64; 4], marks: [[f64; 4]; 2]) -> Value {
    let stage: Vec<_> = STAGES.iter().copied().chain(["unclear"]).collect();
    let person = json!({"type":"object","additionalProperties":false,"required":["life_stage"],
        "properties":{"life_stage":{"enum":stage}}});
    let schema = json!({"type":"object","additionalProperties":false,
        "required":["left_person","right_person","older","interaction","relationship"],
        "properties":{"left_person":person,"right_person":person,
            "older":{"enum":["left","right","similar_age"]},
            "interaction":{"type":"string","maxLength":120},
            "relationship":{"enum":RELATIONS}}});
    let marks = json!([{"label":"L","box":marks[0]},{"label":"R","box":marks[1]}]);
    // Fixed instructions go before the image so the worker caches their prefill.
    json!({"id":id,"image":image,"crop":crop,"marks":marks,"prefix":PROMPT,"prompt":"","schema":crate::worker::schema_text(&schema),
        "max_tokens":OUTPUT_TOKENS})
}

fn accept(target: &Target, id: &str, raw: &Value) -> Result<Row> {
    ensure!(raw["id"] == id, "Worker returned wrong response ID");
    ensure!(raw.get("error").is_none(), "Worker returned error: {raw}");
    let body = &raw["body"];
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::to_string)
            .context("Invalid pair scene")
    };
    let (left, right) = (
        text(&body["left_person"]["life_stage"])?,
        text(&body["right_person"]["life_stage"])?,
    );
    let older = match (body["older"].as_str(), target.owner_left) {
        (Some("similar_age"), _) => "similar",
        (Some("left"), true) | (Some("right"), false) => "owner",
        (Some("left"), false) | (Some("right"), true) => "other",
        _ => anyhow::bail!("Invalid pair scene"),
    };
    let relation = text(&body["relationship"])?;
    ensure!(RELATIONS.contains(&relation.as_str()), "Invalid pair scene");
    let (owner_stage, other_stage) = if target.owner_left {
        (left, right)
    } else {
        (right, left)
    };
    Ok(Row {
        other: target.other.clone(),
        source: target.source.clone(),
        input: target.input.clone(),
        owner_stage,
        other_stage,
        older: older.into(),
        relation,
        interaction: body["interaction"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    })
}

/// An unreadable saved value is treated as no answers: guesses never block.
fn saved(store: &Store, owner: &SubjectRef) -> Result<Saved> {
    Ok(store
        .get_json::<Saved>(KEY)
        .ok()
        .flatten()
        .filter(|s| s.version == VERSION && s.owner == owner.id)
        .unwrap_or_else(|| Saved {
            version: VERSION.into(),
            owner: owner.id.clone(),
            rows: vec![],
        }))
}

fn pair_progress(
    start: Instant,
    pending: usize,
    reused: usize,
    successful: usize,
    failed: usize,
) -> Progress {
    Progress {
        stage: "Looking at people together".into(),
        completed: reused + successful + failed,
        total: reused + pending,
        reused,
        failed,
        elapsed_seconds: start.elapsed().as_secs_f64(),
    }
}

/// Answers every selected photo that has no saved answer yet. Failures are
/// counted and skipped; nothing here is fatal to the dossier.
pub fn run(
    store: &Store,
    index: &EvidenceIndex,
    inference: &Path,
    model: &Path,
    progress: &mut impl FnMut(Progress),
) -> Value {
    let mut attempt = || -> Result<Value> {
        let (Some(owner), people) = eligible(store, index)? else {
            return Ok(json!({"state":"no_owner"}));
        };
        let mut state = saved(store, &owner)?;
        state.rows.retain(|row| {
            people
                .iter()
                .any(|(_, targets)| targets.iter().any(|t| t.input == row.input))
        });
        let reused = state.rows.len();
        // Each person is topped up to their rank's count, as the first pass
        // sampled them: four photos for the twelve most seen, two for the next
        // eighteen, one for everyone after.
        let mut pending = vec![];
        for (rank, (other, targets)) in people.iter().enumerate() {
            let answered = state.rows.iter().filter(|row| &row.other == other).count();
            pending.extend(
                targets
                    .iter()
                    .filter(|t| !state.rows.iter().any(|row| row.input == t.input))
                    .take(crate::sampling::pair_quota(rank).saturating_sub(answered)),
            );
        }
        // Allowances follow this machine's measured image speed, so a
        // throttled Mac still finishes its pair readings.
        let request_seconds =
            crate::visual::paced_deadline(store, "visual-observation", REQUEST_SECONDS)?;
        let total_seconds =
            SECONDS_PER_PHOTO * pending.len() as u64 * request_seconds / REQUEST_SECONDS;
        let started = Instant::now();
        let (mut completed, mut failed, mut streak) = (0, 0, 0);
        let mut reason = None;
        let mut worker = None;
        let assets = &index.sources;
        let mut report = |completed, failed| {
            progress(pair_progress(
                started,
                pending.len(),
                reused,
                completed,
                failed,
            ))
        };
        for target in &pending {
            let left = Duration::from_secs(total_seconds).saturating_sub(started.elapsed());
            if left.is_zero() || streak == MAX_CONSECUTIVE_FAILURES {
                break;
            }
            report(completed, failed);
            // A photo that cannot be read is that photo's problem, not the
            // worker's: count it and move on.
            let original = match assets
                .get(&target.source)
                .context("Missing pair source")
                .and_then(|asset| inventory::extract(store, asset))
            {
                Ok(original) => original,
                Err(error) => {
                    failed += 1;
                    reason.get_or_insert_with(|| format!("{error:#}"));
                    continue;
                }
            };
            let mut one = || -> Result<Row> {
                if worker.is_none() {
                    worker = Some(Worker::start_bounded(
                        inference,
                        &["--model".into(), model.to_string_lossy().into_owned()],
                        left.min(Duration::from_millis(policy::STARTUP_DEADLINE_MS)),
                    )?);
                }
                let id = format!("pair-scene-{}", target.input);
                let raw = worker.as_mut().unwrap().request_bounded(
                    &request(&id, original.path(), target.crop, target.marks),
                    left.min(Duration::from_secs(request_seconds)),
                )?;
                accept(target, &id, &raw)
            };
            match one() {
                Ok(row) => {
                    state.rows.push(row);
                    completed += 1;
                    streak = 0;
                    store.write(|tx| tx.set(KEY, &serde_json::to_string(&state)?))?;
                }
                Err(error) => {
                    failed += 1;
                    streak += 1;
                    reason.get_or_insert_with(|| format!("{error:#}"));
                    // A failed request retires the worker; start a fresh one.
                    worker = None;
                }
            }
        }
        store.write(|tx| tx.set(KEY, &serde_json::to_string(&state)?))?;
        report(completed, failed);
        let unattempted = pending.len() - completed - failed;
        let state = match (completed + reused, failed + unattempted) {
            (_, 0) => "complete",
            (0, _) => "failed",
            _ => "partial",
        };
        let mut status = json!({"state":state,"selected":pending.len() + reused,
            "completed":completed,"reused":reused,"failed":failed,"unattempted":unattempted});
        if let Some(reason) = reason {
            status["first_failure"] = json!(reason);
        }
        Ok(status)
    };
    match attempt() {
        Ok(status) => status,
        Err(error) => json!({"state":"unavailable","reason":format!("{error:#}")}),
    }
}

fn stage(name: &str) -> Option<usize> {
    STAGES.iter().position(|s| *s == name)
}

/// Middle gap; with an even count, the middle value nearer zero, so one odd
/// reading cannot decide a direction by itself.
fn median(mut values: Vec<i64>) -> Option<i64> {
    values.sort_unstable();
    let (low, high) = (
        *values.get(values.len().checked_sub(1)? / 2)?,
        values[values.len() / 2],
    );
    Some(if low.abs() <= high.abs() { low } else { high })
}

/// Combines the saved answers into one guess per named person.
pub fn decide(rows: &[Row]) -> BTreeMap<String, Verdict> {
    let mut by_other = BTreeMap::<&String, Vec<&Row>>::new();
    for row in rows {
        by_other.entry(&row.other).or_default().push(row);
    }
    let mut verdicts = BTreeMap::new();
    let mut gaps = BTreeMap::new();
    for (other, rows) in by_other {
        let count = |test: &dyn Fn(&Row) -> bool| rows.iter().filter(|r| test(r)).count();
        let relation = |name: &str| count(&|r| r.relation == name);
        let usable = count(&|r| r.relation != "unclear");
        // One cropped photo is a single reading, not a pattern: it never
        // decides a role on its own (the library prior guesses instead).
        if usable < MIN_ANSWERS {
            continue;
        }
        // The gap is read photo by photo: the owner's age differs across the
        // library, so childhood photos with a parent must not be judged
        // against how old the owner looks elsewhere.
        let gap = median(
            rows.iter()
                .filter_map(|r| Some(stage(&r.owner_stage)? as i64 - stage(&r.other_stage)? as i64))
                .collect(),
        )
        .unwrap_or(0);
        let (owner_older, other_older) = (
            count(&|r| r.older == "owner"),
            count(&|r| r.older == "other"),
        );
        // A couple is never a generation apart, and siblings rarely three
        // life stages apart: across such a gap those readings are the model
        // mistaking the closeness of a parent and a young child (a hug, a
        // kiss, a child on a lap), so they count as family instead.
        let mistaken = |name: &str, gap_needed: i64| {
            if gap.abs() >= gap_needed {
                relation(name)
            } else {
                0
            }
        };
        // A child or teen is never read as a partner, whatever the model
        // answered for that photo.
        let minor = |name: &str| stage(name).is_some_and(|s| s < ADULT_STAGE);
        let minor_couples =
            count(&|r| r.relation == "couple" && (minor(&r.owner_stage) || minor(&r.other_stage)));
        let (couple, siblings) = (
            (relation("couple") - mistaken("couple", GENERATION_GAP)).saturating_sub(minor_couples),
            relation("siblings") - mistaken("siblings", SIBLING_GAP),
        );
        // Siblings otherwise are not counted: they are never a generation apart.
        let family = relation("parent_and_child")
            + relation("other_relatives")
            + relation("grandparent_and_grandchild")
            + mistaken("couple", GENERATION_GAP)
            + mistaken("siblings", SIBLING_GAP);
        // A generation gap in a family setting is parent and child; a wider one
        // that the model called grandparent is left as a relative.
        // The model calling most photos parent and child, with one side
        // mostly older, counts as a gap even when the life stages are close.
        let said = relation("parent_and_child") * 2 > usable;
        let younger = gap >= 2 || ((gap >= 1 || said) && owner_older * 2 > rows.len());
        let elder = gap <= -2 || ((gap <= -1 || said) && other_older * 2 > rows.len());
        // Contradictory answers: the life stages decide, or neither holds.
        let (younger, elder) = if younger && elder {
            (gap > 0, gap < 0)
        } else {
            (younger, elder)
        };
        let generation = (younger || elder) && family * 2 >= usable && couple * 2 <= usable;
        let (predicate, other_is_parent) = if generation {
            if relation("grandparent_and_grandchild") * 2 > usable {
                (Predicate::RelativeOf, false)
            } else {
                (Predicate::ParentOf, elder)
            }
        } else {
            // Most votes wins; ties go to the closer role.
            let options = [
                (couple, Predicate::PartnerOf),
                (siblings, Predicate::SiblingOf),
                (family, Predicate::RelativeOf),
                (relation("friends"), Predicate::FriendOf),
                (relation("colleagues"), Predicate::ColleagueOf),
            ];
            // Most votes wins, by a clear margin: a tie between roles is not a
            // decision, so the library prior guesses instead.
            let mut votes: Vec<_> = options.iter().map(|o| o.0).collect();
            votes.sort_unstable_by(|a, b| b.cmp(a));
            let best = votes[0];
            if best < MIN_ANSWERS || votes[1] == best {
                continue;
            }
            let choice = options.iter().find(|o| o.0 == best).expect("best vote");
            (choice.1, false)
        };
        if younger || elder {
            gaps.insert(other.clone(), elder);
        }
        verdicts.insert(
            other.clone(),
            Verdict {
                predicate,
                other_is_parent,
            },
        );
    }
    // Someone a generation apart who is mostly pictured in the same photos as
    // the owner's partner or child is most likely family too, even when the
    // model read their own crops as friends or colleagues. Photos with the
    // owner's own parent do not count: the owner's friends appear there too.
    let family: BTreeSet<&String> = rows
        .iter()
        .filter(|row| {
            verdicts.get(&row.other).is_some_and(|v| {
                v.predicate == Predicate::PartnerOf
                    || (v.predicate == Predicate::ParentOf && !v.other_is_parent)
            })
        })
        .map(|row| &row.source)
        .collect();
    for (other, elder) in gaps {
        let verdict = verdicts.get_mut(&other).expect("Saved verdict");
        // A relative verdict (for example a grandparent) is already family.
        if !matches!(
            verdict.predicate,
            Predicate::FriendOf | Predicate::ColleagueOf
        ) {
            continue;
        }
        let theirs: Vec<_> = rows.iter().filter(|row| row.other == other).collect();
        let shared = theirs
            .iter()
            .filter(|row| family.contains(&row.source))
            .count();
        if theirs.len() >= 2 && shared * 2 >= theirs.len() {
            // Someone younger beside the owner's partner or child is most
            // likely the owner's child. Someone older there is as likely the
            // partner's parent as the owner's own, so only family is guessed.
            if elder {
                verdict.predicate = Predicate::RelativeOf;
                verdict.other_is_parent = false;
            } else {
                verdict.predicate = Predicate::ParentOf;
                verdict.other_is_parent = false;
            }
        }
    }
    verdicts
}

/// Named people whose median life-stage gap to the owner (owner's stage
/// minus theirs) passes `keep`, across at least `MIN_ANSWERS` readings: one
/// crop no more decides this than a role.
fn by_stage_gap(rows: &[Row], keep: impl Fn(i64) -> bool) -> BTreeSet<String> {
    let mut gaps = BTreeMap::<&String, Vec<i64>>::new();
    for row in rows {
        if let (Some(owner), Some(other)) = (stage(&row.owner_stage), stage(&row.other_stage)) {
            gaps.entry(&row.other)
                .or_default()
                .push(owner as i64 - other as i64);
        }
    }
    gaps.into_iter()
        .filter(|(_, values)| values.len() >= MIN_ANSWERS)
        .filter(|(_, values)| median(values.clone()).is_some_and(&keep))
        .map(|(other, _)| other.clone())
        .collect()
}

/// People a generation from the owner, older or younger (a median gap of at
/// least `GENERATION_GAP`). Used to keep rule guesses from calling them a
/// partner.
pub fn generation_apart(rows: &[Row]) -> BTreeSet<String> {
    by_stage_gap(rows, |gap| gap.abs() >= GENERATION_GAP)
}

/// People a generation older than the owner.
pub fn generation_older(rows: &[Row]) -> BTreeSet<String> {
    by_stage_gap(rows, |gap| -gap >= GENERATION_GAP)
}

/// People whose pair photos put them at about the owner's life stage.
pub fn same_generation(rows: &[Row]) -> BTreeSet<String> {
    by_stage_gap(rows, |gap| gap == 0)
}

/// People read below adult in a strict majority of at least `MIN_ANSWERS`
/// readings. An even split is not a minor: someone read as a teenager in half
/// their photos and as an adult in the rest may well be an adult.
pub fn minors(rows: &[Row]) -> BTreeSet<String> {
    let mut stages = BTreeMap::<&String, Vec<i64>>::new();
    for row in rows {
        if let Some(other) = stage(&row.other_stage) {
            stages.entry(&row.other).or_default().push(other as i64);
        }
    }
    stages
        .into_iter()
        .filter(|(_, values)| values.len() >= MIN_ANSWERS)
        .filter(|(_, values)| {
            2 * values.iter().filter(|v| **v < ADULT_STAGE as i64).count() > values.len()
        })
        .map(|(other, _)| other.clone())
        .collect()
}

/// Saved pair-photo readings for the current owner: role guesses, and the
/// people a generation apart from or the same age as the owner. All empty
/// when none were made.
pub fn readings(
    store: &Store,
    index: &EvidenceIndex,
) -> Result<(BTreeMap<String, Verdict>, relationships::Ages)> {
    let rows = current_rows(store, index)?;
    Ok((decide(&rows), ages(&rows, index)))
}

/// Age readings from the pair photos, joined by the life stages the
/// relationship scenes gave the owner and a named person in the same photo.
/// A pair photo's own reading wins for that photo. Scene readings only shape
/// the ages (never a role vote), so a child pictured with the owner in photos
/// the pair scenes did not ask about is still known to be a generation
/// younger and is not guessed a partner.
pub fn ages(rows: &[Row], index: &EvidenceIndex) -> relationships::Ages {
    let asked: BTreeSet<(&str, &str)> = rows
        .iter()
        .map(|r| (r.other.as_str(), r.source.as_str()))
        .collect();
    let scenes: Vec<Row> = scene_stages(index)
        .into_iter()
        .filter(|r| !asked.contains(&(r.other.as_str(), r.source.as_str())))
        .collect();
    let all: Vec<Row> = rows.iter().cloned().chain(scenes).collect();
    relationships::Ages {
        apart: generation_apart(&all),
        older: generation_older(&all),
        similar: same_generation(&all),
        minors: minors(&all),
        owner_stages: owner_stages(rows, index),
    }
}

/// One stage-only row per photo in which a relationship scene read the life
/// stage of both the owner and a named person.
fn scene_stages(index: &EvidenceIndex) -> Vec<Row> {
    let Some(scope) = index.scope.as_ref() else {
        return vec![];
    };
    let Some(owner) = scope.owner.as_ref() else {
        return vec![];
    };
    let mut by_source = BTreeMap::<&String, BTreeMap<&String, &'static str>>::new();
    for row in index.evidence.values() {
        let EvidenceFeature::PersonAppearance {
            subject,
            description,
            ..
        } = &row.feature
        else {
            continue;
        };
        let Some(stage) = relationship_scene::life_stage_of(description) else {
            continue;
        };
        if subject.id != owner.id && !scope.named_subject_ids.contains(&subject.id) {
            continue;
        }
        for source in &row.root_sources {
            by_source
                .entry(source)
                .or_default()
                .entry(&subject.id)
                .or_insert(stage);
        }
    }
    let mut out = vec![];
    for (source, stages) in by_source {
        let Some(mine) = stages.get(&owner.id) else {
            continue;
        };
        for (other, theirs) in stages.iter().filter(|(id, _)| **id != &owner.id) {
            out.push(Row {
                other: (*other).clone(),
                source: source.clone(),
                input: String::new(),
                owner_stage: (*mine).into(),
                other_stage: (*theirs).into(),
                older: String::new(),
                relation: "unclear".into(),
                interaction: String::new(),
            });
        }
    }
    out
}

/// The owner's life stage in each pair photo, by the photo's year, as an
/// index into the stages from baby to older adult.
fn owner_stages(rows: &[Row], index: &EvidenceIndex) -> Vec<(i32, usize)> {
    rows.iter()
        .filter_map(|row| {
            let year = index
                .sources
                .get(&row.source)
                .filter(|a| !a.date_conflict)?
                .capture_day
                .as_deref()?
                .get(..4)?
                .parse()
                .ok()?;
            Some((year, stage(&row.owner_stage)?))
        })
        .collect()
}

/// Index of the first adult life stage ("young_adult").
pub const ADULT_STAGE: usize = 3;
/// Index of "middle_adult", past study age.
pub const SETTLED_ADULT_STAGE: usize = 4;

pub(crate) fn current_rows(store: &Store, index: &EvidenceIndex) -> Result<Vec<Row>> {
    let Some(owner) = index.scope.as_ref().and_then(|s| s.owner.as_ref()) else {
        return Ok(vec![]);
    };
    // Only answers for photos that would still be chosen count: an excluded
    // photo, a renamed or merged person or a moved face retires its answer.
    let current: BTreeSet<_> = eligible(store, index)?
        .1
        .into_iter()
        .flat_map(|(_, targets)| targets)
        .map(|target| target.input)
        .collect();
    let mut rows = saved(store, owner)?.rows;
    rows.retain(|row| current.contains(&row.input));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_counter_includes_reuse_and_failures_without_claiming_unattempted_pairs() {
        let full = pair_progress(Instant::now(), 77, 2, 77, 0);
        assert_eq!((full.completed, full.total), (79, 79));
        let stopped = pair_progress(Instant::now(), 77, 2, 3, 2);
        assert_eq!(
            (
                stopped.completed,
                stopped.total,
                stopped.failed,
                stopped.reused
            ),
            (7, 79, 2, 2)
        );
    }

    fn row(other: &str, owner: &str, theirs: &str, older: &str, relation: &str) -> Row {
        Row {
            other: other.into(),
            source: other.into(),
            input: String::new(),
            owner_stage: owner.into(),
            other_stage: theirs.into(),
            older: older.into(),
            relation: relation.into(),
            interaction: String::new(),
        }
    }

    #[test]
    fn minors_need_two_readings_with_a_median_below_adult() {
        let rows = vec![
            // Mostly read as a child or teen; one odd adult reading.
            row("k", "middle_adult", "child", "owner", "unclear"),
            row("k", "middle_adult", "teen", "owner", "unclear"),
            row("k", "middle_adult", "young_adult", "owner", "unclear"),
            // One reading only.
            row("t", "young_adult", "teen", "owner", "friends"),
            // Mostly adult; one child reading.
            row("y", "young_adult", "young_adult", "similar", "friends"),
            row("y", "young_adult", "child", "owner", "friends"),
            row("y", "young_adult", "young_adult", "similar", "friends"),
            // Stages that are not on the scale do not count.
            row("u", "young_adult", "unknown", "similar", "friends"),
            row("u", "young_adult", "teen", "similar", "friends"),
        ];
        assert_eq!(minors(&rows), BTreeSet::from(["k".to_string()]));
    }

    #[test]
    fn an_even_split_of_teen_and_adult_readings_is_not_a_minor() {
        let rows = vec![
            row("e", "young_adult", "teen", "similar", "unclear"),
            row("e", "young_adult", "teen", "similar", "unclear"),
            row("e", "young_adult", "young_adult", "similar", "unclear"),
            row("e", "young_adult", "young_adult", "similar", "unclear"),
            // Three of four below adult is a majority.
            row("m", "young_adult", "teen", "similar", "unclear"),
            row("m", "young_adult", "child", "similar", "unclear"),
            row("m", "young_adult", "teen", "similar", "unclear"),
            row("m", "young_adult", "young_adult", "similar", "unclear"),
        ];
        assert_eq!(minors(&rows), BTreeSet::from(["m".to_string()]));
    }

    #[test]
    fn a_teen_beside_a_young_adult_is_never_read_as_a_couple() {
        let rows = vec![
            row("t", "young_adult", "teen", "owner", "couple"),
            row("t", "young_adult", "teen", "owner", "couple"),
            row("t", "young_adult", "teen", "owner", "couple"),
        ];
        let verdicts = decide(&rows);
        assert!(
            verdicts
                .get("t")
                .is_none_or(|v| v.predicate != Predicate::PartnerOf),
            "{verdicts:?}"
        );
    }

    #[test]
    fn votes_become_partner_child_and_parent_guesses() {
        let rows = vec![
            row(
                "spouse",
                "middle_adult",
                "middle_adult",
                "similar",
                "couple",
            ),
            row(
                "spouse",
                "middle_adult",
                "middle_adult",
                "similar",
                "couple",
            ),
            row("spouse", "middle_adult", "young_adult", "owner", "unclear"),
            row("teen", "middle_adult", "teen", "owner", "other_relatives"),
            row(
                "teen",
                "middle_adult",
                "young_adult",
                "owner",
                "parent_and_child",
            ),
            row(
                "adult-child",
                "middle_adult",
                "young_adult",
                "owner",
                "other_relatives",
            ),
            row(
                "adult-child",
                "young_adult",
                "young_adult",
                "similar",
                "other_relatives",
            ),
            row(
                "adult-child",
                "middle_adult",
                "young_adult",
                "owner",
                "unclear",
            ),
            row(
                "elder",
                "middle_adult",
                "older_adult",
                "other",
                "parent_and_child",
            ),
            row(
                "elder",
                "young_adult",
                "older_adult",
                "other",
                "parent_and_child",
            ),
            row(
                "friend",
                "middle_adult",
                "middle_adult",
                "similar",
                "friends",
            ),
            row(
                "friend",
                "middle_adult",
                "middle_adult",
                "similar",
                "friends",
            ),
            row("unseen", "middle_adult", "unclear", "similar", "unclear"),
            // One reading, or a tie between roles, decides nothing.
            row("once", "middle_adult", "middle_adult", "similar", "couple"),
            row("tied", "middle_adult", "middle_adult", "similar", "couple"),
            row("tied", "middle_adult", "middle_adult", "similar", "friends"),
        ];
        let verdicts = decide(&rows);
        let role = |id: &str| {
            let v = &verdicts[id];
            (v.predicate, v.other_is_parent)
        };
        assert_eq!(role("spouse"), (Predicate::PartnerOf, false));
        assert_eq!(role("teen"), (Predicate::ParentOf, false));
        assert_eq!(role("adult-child"), (Predicate::ParentOf, false));
        assert_eq!(role("elder"), (Predicate::ParentOf, true));
        assert_eq!(role("friend"), (Predicate::FriendOf, false));
        assert!(!verdicts.contains_key("unseen"));
        assert!(!verdicts.contains_key("once"));
        assert!(!verdicts.contains_key("tied"));
    }

    #[test]
    fn a_younger_person_in_the_family_photos_is_guessed_as_a_child() {
        let at = |mut row: Row, source: &str| {
            row.source = source.into();
            row
        };
        let rows = vec![
            at(
                row("kid", "middle_adult", "teen", "owner", "parent_and_child"),
                "a",
            ),
            at(
                row("kid", "middle_adult", "teen", "owner", "parent_and_child"),
                "b",
            ),
            at(
                row(
                    "older-kid",
                    "middle_adult",
                    "young_adult",
                    "owner",
                    "friends",
                ),
                "a",
            ),
            at(
                row(
                    "older-kid",
                    "middle_adult",
                    "young_adult",
                    "owner",
                    "friends",
                ),
                "b",
            ),
            at(
                row(
                    "junior",
                    "middle_adult",
                    "young_adult",
                    "owner",
                    "colleagues",
                ),
                "c",
            ),
            at(
                row(
                    "junior",
                    "middle_adult",
                    "young_adult",
                    "owner",
                    "colleagues",
                ),
                "d",
            ),
        ];
        let verdicts = decide(&rows);
        assert_eq!(verdicts["older-kid"].predicate, Predicate::ParentOf);
        assert!(!verdicts["older-kid"].other_is_parent);
        assert_eq!(verdicts["junior"].predicate, Predicate::ColleagueOf);
    }

    #[test]
    fn an_older_person_in_the_partners_photos_is_family_not_assumed_the_owners_parent() {
        let at = |mut row: Row, source: &str| {
            row.source = source.into();
            row
        };
        let mut rows = vec![];
        for source in ["a", "b"] {
            rows.push(at(
                row(
                    "spouse",
                    "middle_adult",
                    "middle_adult",
                    "similar",
                    "couple",
                ),
                source,
            ));
            rows.push(at(
                row("in-law", "middle_adult", "older_adult", "other", "friends"),
                source,
            ));
        }
        let verdicts = decide(&rows);
        assert_eq!(verdicts["in-law"].predicate, Predicate::RelativeOf);
        assert!(!verdicts["in-law"].other_is_parent);
        // A generation gap needs two readings, like a role.
        let toddler = || row("toddler", "young_adult", "baby", "owner", "unclear");
        let peer = || row("peer", "young_adult", "young_adult", "similar", "friends");
        assert!(generation_apart(&[toddler(), peer()]).is_empty());
        let apart = generation_apart(&[toddler(), toddler(), peer(), peer()]);
        assert_eq!(apart, BTreeSet::from(["toddler".to_string()]));
    }

    #[test]
    fn family_photos_do_not_turn_grandparents_or_childhood_friends_into_parents_or_children() {
        let at = |mut row: Row, source: &str| {
            row.source = source.into();
            row
        };
        let rows = vec![
            // The owner's child, and a grandparent in the same photos.
            at(
                row("kid", "middle_adult", "child", "owner", "parent_and_child"),
                "a",
            ),
            at(
                row("kid", "middle_adult", "child", "owner", "parent_and_child"),
                "b",
            ),
            at(
                row(
                    "gran",
                    "middle_adult",
                    "older_adult",
                    "other",
                    "grandparent_and_grandchild",
                ),
                "a",
            ),
            at(
                row(
                    "gran",
                    "middle_adult",
                    "older_adult",
                    "other",
                    "grandparent_and_grandchild",
                ),
                "b",
            ),
            // Childhood photos: the owner's mother, and a friend beside her who
            // looks younger than the owner in one of them.
            at(
                row("mum", "child", "middle_adult", "other", "parent_and_child"),
                "c",
            ),
            at(
                row("mum", "child", "middle_adult", "other", "parent_and_child"),
                "d",
            ),
            at(
                row("mum", "teen", "middle_adult", "other", "parent_and_child"),
                "e",
            ),
            at(
                row("mum", "child", "middle_adult", "other", "other_relatives"),
                "f",
            ),
            at(row("pal", "teen", "child", "owner", "friends"), "c"),
            at(row("pal", "teen", "child", "owner", "friends"), "d"),
        ];
        let verdicts = decide(&rows);
        let role = |id: &str| (verdicts[id].predicate, verdicts[id].other_is_parent);
        assert_eq!(role("kid"), (Predicate::ParentOf, false));
        assert_eq!(role("gran"), (Predicate::RelativeOf, false));
        // Judged photo by photo, not against the owner's usual adult age.
        assert_eq!(role("mum"), (Predicate::ParentOf, true));
        assert_eq!(role("pal"), (Predicate::FriendOf, false));
    }

    #[test]
    fn siblings_with_an_age_gap_stay_siblings_and_odd_readings_do_not_decide() {
        let at = |mut row: Row, source: &str| {
            row.source = source.into();
            row
        };
        let mut rows = vec![
            row("little", "teen", "child", "owner", "siblings"),
            row("little", "teen", "child", "owner", "siblings"),
            row("little", "teen", "child", "owner", "siblings"),
            row("big", "young_adult", "middle_adult", "other", "siblings"),
            row("big", "young_adult", "middle_adult", "other", "siblings"),
            // Stages say the other is younger, "older" says the opposite.
            row("mixed", "middle_adult", "teen", "other", "parent_and_child"),
            row("mixed", "middle_adult", "teen", "other", "parent_and_child"),
        ];
        // The partner, and a friend in the same photos with one misread.
        for source in ["a", "b"] {
            rows.push(at(
                row(
                    "spouse",
                    "middle_adult",
                    "middle_adult",
                    "similar",
                    "couple",
                ),
                source,
            ));
        }
        rows.push(at(
            row(
                "friend",
                "middle_adult",
                "middle_adult",
                "similar",
                "friends",
            ),
            "a",
        ));
        rows.push(at(
            row("friend", "young_adult", "older_adult", "other", "friends"),
            "b",
        ));
        // An older colleague seen once beside the partner.
        rows.push(at(
            row(
                "senior",
                "middle_adult",
                "older_adult",
                "other",
                "colleagues",
            ),
            "a",
        ));
        let verdicts = decide(&rows);
        let role = |id: &str| (verdicts[id].predicate, verdicts[id].other_is_parent);
        assert_eq!(role("little"), (Predicate::SiblingOf, false));
        assert_eq!(role("big"), (Predicate::SiblingOf, false));
        assert_eq!(role("mixed"), (Predicate::ParentOf, false));
        assert_eq!(role("friend"), (Predicate::FriendOf, false));
        // Seen once: no pair-photo verdict at all, so nothing to propagate.
        assert!(!verdicts.contains_key("senior"));
        assert_eq!(median(vec![0, -2]), Some(0));
        assert_eq!(median(vec![0, 2]), Some(0));
        assert_eq!(median(vec![-3, -2, 1]), Some(-2));
        assert_eq!(median(vec![]), None);
    }

    #[test]
    fn a_young_child_misread_as_partner_sibling_or_friend_is_still_the_owners_child() {
        let at = |mut row: Row, source: &str| {
            row.source = source.into();
            row
        };
        let rows = vec![
            // A baby and a toddler held close: posed like a couple.
            at(row("baby", "young_adult", "baby", "owner", "couple"), "b1"),
            at(row("baby", "young_adult", "baby", "owner", "couple"), "b2"),
            at(
                row("baby", "young_adult", "child", "owner", "unclear"),
                "b3",
            ),
            // A child next to a middle-aged owner read as siblings.
            at(
                row("kid", "middle_adult", "child", "owner", "siblings"),
                "k1",
            ),
            at(
                row("kid", "middle_adult", "child", "owner", "siblings"),
                "k2",
            ),
            at(
                row("kid", "middle_adult", "teen", "owner", "parent_and_child"),
                "k3",
            ),
            // A child who grows up across the library: baby to young adult,
            // the owner from young to middle adult.
            at(
                row("grown", "young_adult", "baby", "owner", "parent_and_child"),
                "g1",
            ),
            at(
                row("grown", "young_adult", "child", "owner", "couple"),
                "g2",
            ),
            at(
                row("grown", "middle_adult", "teen", "owner", "other_relatives"),
                "g3",
            ),
            at(
                row(
                    "grown",
                    "middle_adult",
                    "young_adult",
                    "owner",
                    "parent_and_child",
                ),
                "g4",
            ),
            // The owner's own parent, in the owner's childhood and adult years.
            at(
                row("elder", "child", "middle_adult", "other", "couple"),
                "e1",
            ),
            at(
                row("elder", "teen", "middle_adult", "other", "parent_and_child"),
                "e2",
            ),
            at(
                row(
                    "elder",
                    "middle_adult",
                    "older_adult",
                    "other",
                    "parent_and_child",
                ),
                "e3",
            ),
            // A couple of about the same age stays a couple.
            at(
                row("spouse", "young_adult", "young_adult", "similar", "couple"),
                "s1",
            ),
            at(
                row("spouse", "young_adult", "middle_adult", "other", "couple"),
                "s2",
            ),
            // Siblings a little apart stay siblings.
            at(
                row("little", "young_adult", "teen", "owner", "siblings"),
                "l1",
            ),
            at(
                row("little", "young_adult", "teen", "owner", "siblings"),
                "l2",
            ),
        ];
        let verdicts = decide(&rows);
        let role = |id: &str| (verdicts[id].predicate, verdicts[id].other_is_parent);
        // The owner is the parent: other_is_parent is false.
        assert_eq!(role("baby"), (Predicate::ParentOf, false));
        assert_eq!(role("kid"), (Predicate::ParentOf, false));
        assert_eq!(role("grown"), (Predicate::ParentOf, false));
        // The named person is the owner's parent.
        assert_eq!(role("elder"), (Predicate::ParentOf, true));
        assert_eq!(role("spouse"), (Predicate::PartnerOf, false));
        assert_eq!(role("little"), (Predicate::SiblingOf, false));
        // A child read only as friends is never a partner: a tie or a friends
        // reading, and the age readings keep it from the partner rule.
        let friendly = [
            row("pal", "middle_adult", "child", "owner", "friends"),
            row("pal", "middle_adult", "child", "owner", "couple"),
            row("pal", "middle_adult", "child", "owner", "couple"),
        ];
        assert_ne!(decide(&friendly)["pal"].predicate, Predicate::PartnerOf);
        assert!(generation_apart(&friendly).contains("pal"));
        assert!(!generation_older(&friendly).contains("pal"));
    }

    #[test]
    fn crops_need_complete_boxes_and_stay_inside_the_photo() {
        let face = |b: &[f64]| Face {
            id: "f".into(),
            asset: "a".into(),
            index: 0,
            box_normalized: b.to_vec(),
            detection_confidence: 1.0,
            embedding: vec![],
            thumbnail: String::new(),
            pixels: None,
            sharpness: None,
        };
        let (a, b) = (face(&[0.1, 0.3, 0.1, 0.1]), face(&[0.7, 0.35, 0.2, 0.2]));
        let crop = crop(&a, &b).unwrap();
        assert!(crop[0] < 0.1 && crop[0] >= 0.0 && crop[1] < 0.3);
        assert!(crop[0] + crop[2] <= 1.0 && crop[1] + crop[3] <= 1.0);
        assert!(crop[0] + crop[2] > 0.9);
        assert!(!boxed(&face(&[0.1, 0.2])) && !boxed(&face(&[0.1, 0.2, f64::NAN, 0.1])));
        assert!(super::crop(&a, &face(&[])).is_none());
    }

    #[test]
    fn answers_are_read_from_the_owners_side() {
        let target = Target {
            other: "p".into(),
            source: "s".into(),
            input: "i".into(),
            crop: [0.0, 0.0, 1.0, 1.0],
            owner_left: false,
            marks: [[0.1, 0.1, 0.2, 0.2], [0.6, 0.1, 0.2, 0.2]],
        };
        let raw = json!({"id":"x","body":{"left_person":{"life_stage":"child"},
            "right_person":{"life_stage":"middle_adult"},"older":"right",
            "interaction":"holding  hands","relationship":"parent_and_child"}});
        let row = accept(&target, "x", &raw).unwrap();
        assert_eq!(
            (
                row.owner_stage.as_str(),
                row.other_stage.as_str(),
                row.older.as_str()
            ),
            ("middle_adult", "child", "owner")
        );
        assert_eq!(row.interaction, "holding hands");
        assert!(accept(&target, "y", &raw).is_err());
        let request = request("x", Path::new("/tmp/a.jpg"), target.crop, target.marks);
        assert_eq!(request["crop"], json!([0.0, 0.0, 1.0, 1.0]));
        assert_eq!(request["marks"][0]["label"], "L");
        assert_eq!(request["marks"][1]["box"], json!([0.6, 0.1, 0.2, 0.2]));
    }
}
