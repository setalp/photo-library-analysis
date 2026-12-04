//! Explicit participant relationships, with identity membership and time scope.
use super::{Claim, Entity, Profile, active_reviews, context, date, new_claim, reviews};
use crate::{
    evidence,
    scouting::{self, Person},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const ROLES: &[(&str, &str)] = &[
    ("parent", "Parent of"),
    ("child", "Child of"),
    ("sibling", "Sibling of"),
    ("partner", "Partner of"),
    ("spouse", "Spouse of"),
    ("extended_family", "Extended family of"),
    ("school_friend", "School friend of"),
    ("college_friend", "College friend of"),
    ("work_friend", "Work friend of"),
    ("colleague", "Colleague of"),
    ("friend", "Friend of"),
];
pub const PLACE_ROLES: &[(&str, &str)] = &[
    ("home", "Home"),
    ("work", "Office / workplace"),
    ("school", "School"),
    ("college", "College / university"),
    ("social", "Social venue"),
    ("other", "Other recurring place"),
];

fn binding(people: &[Person], pid: &str) -> Result<Value> {
    let p = people
        .iter()
        .find(|p| p.id == pid)
        .context("Choose a visible person")?;
    ensure!(!p.faces.is_empty(), "Person no longer has active sources");
    Ok(json!({"person":p.id,"faces":p.faces.iter().map(|f| &f.id).collect::<BTreeSet<_>>()}))
}
fn resolve<'a>(value: &Value, people: &'a [Person]) -> Option<&'a Person> {
    let faces = value["faces"].as_array()?;
    if faces.is_empty() {
        return None;
    }
    let matches: Vec<_> = people
        .iter()
        .filter(|p| faces.iter().all(|f| p.faces.iter().any(|pf| *f == pf.id)))
        .collect();
    (matches.len() == 1).then(|| matches[0])
}
pub fn prepare(
    store: &Store,
    profile: &Profile,
    action: &str,
    body: &Value,
    row: &mut Value,
) -> Result<()> {
    let first = body["first"].as_str().unwrap_or("");
    let last = body["last"].as_str().unwrap_or("");
    ensure!(
        (first.is_empty() || date(first).is_some()) && (last.is_empty() || date(last).is_some()),
        "Dates must be YYYY-MM-DD or blank"
    );
    ensure!(
        first.is_empty() || last.is_empty() || first <= last,
        "End date must follow start date"
    );
    row["first"] = json!(first);
    row["last"] = json!(last);
    let role = body["role"].as_str().context("Choose a role")?;
    row["role"] = json!(role);
    if action == "relationship" {
        ensure!(
            ROLES.iter().any(|(r, _)| *r == role),
            "Unknown relationship role"
        );
        let excluded = evidence::excluded(store)?;
        let mut people = scouting::people(store)?;
        for p in &mut people {
            p.faces.retain(|f| !excluded.contains(&f.asset));
        }
        let left = body["left"].as_str().context("Choose the first person")?;
        let right = body["right"].as_str().context("Choose the second person")?;
        ensure!(left != right, "Choose two different people");
        row["left"] = binding(&people, left)?;
        row["right"] = binding(&people, right)?;
    } else {
        ensure!(
            PLACE_ROLES.iter().any(|(r, _)| *r == role),
            "Unknown place role"
        );
        let c = profile
            .claims
            .iter()
            .find(|c| c.id == body["claim"])
            .context("Place changed; refresh")?;
        ensure!(
            c.basis == body["basis"],
            "Evidence changed; refresh before reviewing"
        );
        ensure!(
            ["base", "venue"].contains(&c.context["kind"].as_str().unwrap_or("")),
            "Choose a recurring place or base period"
        );
        let e = profile
            .entities
            .iter()
            .find(|e| e.id == c.context["place_id"])
            .context("Place unavailable")?;
        row["place"] = json!(e.id);
        row["place_signature"] = json!(e.signature);
        // The UI scopes this confirmation to the displayed historical interval.
        row["first"] = c.context["first"].clone();
        row["last"] = c.context["last"].clone();
    }
    Ok(())
}
pub fn apply_place_review(store: &Store, entities: &[Entity], c: &mut Claim) -> Result<()> {
    let rows = reviews(store)?;
    if let Some(r) = active_reviews(&rows).into_iter().rev().find(|r| {
        r["action"] == "place_role"
            && r["place"] == c.context["place_id"]
            && r["first"].as_str() <= c.context["first"].as_str()
            && r["last"].as_str() >= c.context["last"].as_str()
            && entities
                .iter()
                .any(|e| e.id == r["place"] && e.signature == r["place_signature"])
    }) {
        let label = PLACE_ROLES
            .iter()
            .find(|(key, _)| *key == r["role"])
            .map(|(_, label)| *label)
            .unwrap_or("Place");
        c.detail = format!("{label} during the displayed period — supplied by you.");
        c.best_guess = None;
        c.status = "participant-confirmed".into();
        c.attribution = "Participant-supplied place role".into();
        c.context["participant_role"] =
            json!({"role":r["role"],"label":label,"review_seq":r["seq"]});
        c.context["roles"] = json!([{"role":r["role"],"label":label,"period":c.period,"source_ids":[],"review_seq":r["seq"]}]);
        c.review = Some(r.clone());
    }
    Ok(())
}
pub(crate) fn context_anchors(store: &Store, people: &[Person]) -> Result<Vec<Value>> {
    let rows = reviews(store)?;
    let mut result = vec![];
    for r in active_reviews(&rows)
        .into_iter()
        .filter(|r| r["action"] == "relationship")
    {
        let (Some(left), Some(right)) = (resolve(&r["left"], people), resolve(&r["right"], people))
        else {
            continue;
        };
        if left.id == right.id {
            continue;
        }
        let tag = match r["role"].as_str().unwrap_or("") {
            "colleague" | "work_friend" => "work",
            "school_friend" => "school",
            "college_friend" => "college",
            "parent" | "child" | "partner" | "spouse" | "sibling" | "extended_family" => "home",
            "friend" => "social",
            _ => continue,
        };
        result.push(json!({"left":left.id,"right":right.id,"tag":tag,"first":r["first"],"last":r["last"],"review_seq":r["seq"]}));
    }
    Ok(result)
}
pub fn add(
    store: &Store,
    people: &[Person],
    entities: &[Entity],
    claims: &mut Vec<Claim>,
) -> Result<()> {
    let rows = reviews(store)?;
    let mut edges = vec![];
    for r in active_reviews(&rows)
        .into_iter()
        .filter(|r| r["action"] == "relationship")
    {
        let Some(left) = resolve(&r["left"], people) else {
            continue;
        };
        let Some(right) = resolve(&r["right"], people) else {
            continue;
        };
        if left.id == right.id {
            continue;
        }
        let role = r["role"].as_str().unwrap_or("");
        let Some((_, label)) = ROLES.iter().find(|(key, _)| *key == role) else {
            continue;
        };
        let name = |pid: &str| {
            entities
                .iter()
                .find(|e| e.id == pid)
                .map(|e| e.label.as_str())
                .unwrap_or("Unnamed person")
        };
        let mut c = new_claim(
            "relationships",
            vec![left.id.clone(), right.id.clone()],
            format!("{} & {}", name(&left.id), name(&right.id)),
            format!(
                "{} is {} {}.",
                name(&left.id),
                label.to_lowercase(),
                name(&right.id)
            ),
            "participant-confirmed",
            vec![],
            &BTreeMap::new(),
        );
        c.predicate = format!("participant_{role}_{}", r["seq"]);
        c.period = scope(r);
        c.context = json!({"version":context::VERSION,"kind":"relationship","people":[],"roles":[{"role":role,"label":label,"period":c.period,"source_ids":[],"review_seq":r["seq"]}],"review_dependencies":[r["seq"]]});
        c.attribution = "Relationship supplied by you; not inferred from face appearance".into();
        c.review = Some(r.clone());
        claims.push(c);
        if role == "parent" {
            edges.push((left.id.clone(), right.id.clone(), r));
        }
        if role == "child" {
            edges.push((right.id.clone(), left.id.clone(), r));
        }
    }
    // A grandparent link follows two explicit parent/child statements. Do not
    // infer biological/full/half kinship or parenting from a partner's identity.
    let mut emitted = BTreeSet::new();
    for (a, b, r1) in &edges {
        for (b2, c, r2) in &edges {
            if b != b2 || a == c || !emitted.insert((a.clone(), c.clone())) {
                continue;
            }
            let first = [
                r1["first"].as_str().unwrap_or(""),
                r2["first"].as_str().unwrap_or(""),
            ]
            .into_iter()
            .max()
            .unwrap();
            let last = [
                r1["last"].as_str().unwrap_or(""),
                r2["last"].as_str().unwrap_or(""),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .min()
            .unwrap_or("");
            if !first.is_empty() && !last.is_empty() && first > last {
                continue;
            }
            let name = |pid: &str| {
                entities
                    .iter()
                    .find(|e| e.id == pid)
                    .map(|e| e.label.as_str())
                    .unwrap_or("Unnamed person")
            };
            let mut claim = new_claim(
                "relationships",
                vec![a.clone(), c.clone()],
                format!("{} & {}", name(a), name(c)),
                format!(
                    "{} is a grandparent of {}, following the two parent relationships you supplied through {}.",
                    name(a),
                    name(c),
                    name(b)
                ),
                "derived from participant feedback",
                vec![],
                &BTreeMap::new(),
            );
            claim.predicate = "participant_chain_grandparent".into();
            claim.period = scope(&json!({"first":first,"last":last}));
            claim.attribution =
                "Two participant-supplied parent links; no appearance inference".into();
            claim.context = json!({"version":context::VERSION,"kind":"relationship","people":[],"roles":[],"review_dependencies":[r1["seq"],r2["seq"]],"via_person":b});
            claims.push(claim);
        }
    }
    // Explicit links supersede generic guesses only for their stated interval.
    let explicit: Vec<_> = claims
        .iter()
        .filter(|c| c.predicate.starts_with("participant_"))
        .map(|c| (c.subjects.clone(), c.period.clone()))
        .collect();
    for c in claims.iter_mut().filter(|c| {
        c.domain == "relationships"
            && !c.predicate.starts_with("participant_")
            && c.fact_ids.is_empty()
    }) {
        if explicit.iter().any(|(subjects, period)| {
            subjects.len() == c.subjects.len()
                && subjects.iter().all(|s| c.subjects.contains(s))
                && period == "Period not specified by you"
        }) {
            c.best_guess = None;
            c.status = "supporting observation".into();
            c.detail =
                "Shared photographs and contexts; see the relationship you supplied for this pair."
                    .into();
            c.context["version"] = json!(context::VERSION);
        }
    }
    Ok(())
}
fn scope(r: &Value) -> String {
    let first = r["first"].as_str().unwrap_or("");
    let last = r["last"].as_str().unwrap_or("");
    if first.is_empty() && last.is_empty() {
        "Period not specified by you".into()
    } else {
        format!(
            "{} – {} (your supplied period)",
            if first.is_empty() {
                "start unspecified"
            } else {
                first
            },
            if last.is_empty() {
                "end unspecified"
            } else {
                last
            }
        )
    }
}
