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
const MAX_PEOPLE: usize = 12;
const PER_PERSON: usize = 4;
/// Answers a role needs before the pair-photo guess decides it.
const MIN_ANSWERS: usize = 2;
/// Median life-stage steps (baby, child, teen, young adult, middle adult,
/// older adult) that rule out a partner guess for a pair.
pub const GENERATION_GAP: i64 = 2;
const OUTPUT_TOKENS: usize = 200;
const REQUEST_SECONDS: u64 = 120;
const TOTAL_SECONDS: u64 = 900;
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
    people.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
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
    json!({"id":id,"image":image,"crop":crop,"marks":marks,"prompt":PROMPT,"schema":crate::worker::schema_text(&schema),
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
        // Each of the most-seen people is topped up to the per-person count.
        let mut pending = vec![];
        for (other, targets) in people.iter().take(MAX_PEOPLE) {
            let answered = state.rows.iter().filter(|row| &row.other == other).count();
            pending.extend(
                targets
                    .iter()
                    .filter(|t| !state.rows.iter().any(|row| row.input == t.input))
                    .take(PER_PERSON.saturating_sub(answered)),
            );
        }
        let started = Instant::now();
        let (mut completed, mut failed, mut streak) = (0, 0, 0);
        let mut reason = None;
        let mut worker = None;
        let assets = &index.sources;
        for target in &pending {
            let left = Duration::from_secs(TOTAL_SECONDS).saturating_sub(started.elapsed());
            if left.is_zero() || streak == MAX_CONSECUTIVE_FAILURES {
                break;
            }
            progress(Progress {
                stage: "Looking at people together".into(),
                completed: completed + failed,
                total: pending.len(),
                reused,
                failed,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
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
                    left.min(Duration::from_secs(REQUEST_SECONDS)),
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
        // Siblings are family but never a generation apart.
        let family = relation("parent_and_child")
            + relation("other_relatives")
            + relation("grandparent_and_grandchild");
        let couple = relation("couple");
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
                (relation("siblings"), Predicate::SiblingOf),
                (
                    relation("other_relatives")
                        + relation("parent_and_child")
                        + relation("grandparent_and_grandchild"),
                    Predicate::RelativeOf,
                ),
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

/// Named people whose cropped photos put them a generation from the owner
/// (median life-stage gap of at least `GENERATION_GAP`) across at least
/// `MIN_ANSWERS` readings: one crop no more decides this than a role. Used to
/// keep rule guesses from calling them a partner.
pub fn generation_apart(rows: &[Row]) -> BTreeSet<String> {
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
        .filter(|(_, values)| median(values.clone()).is_some_and(|gap| gap.abs() >= GENERATION_GAP))
        .map(|(other, _)| other.clone())
        .collect()
}

/// Saved pair-photo readings for the current owner: role guesses, and the
/// people a generation apart from the owner. Both empty when none were made.
pub fn readings(
    store: &Store,
    index: &EvidenceIndex,
) -> Result<(BTreeMap<String, Verdict>, BTreeSet<String>)> {
    let rows = current_rows(store, index)?;
    Ok((decide(&rows), generation_apart(&rows)))
}

fn current_rows(store: &Store, index: &EvidenceIndex) -> Result<Vec<Row>> {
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
