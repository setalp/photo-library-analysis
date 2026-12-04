//! Reconcile the proposed readings with the same inventory, named attendance
//! and reviewed claims from which the complete report was assembled.
use super::{Claim, Profile, date, questions};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Scope {
    pub active: BTreeSet<String>,
    pub dates: BTreeMap<String, String>,
    pub attendance: BTreeMap<String, BTreeSet<String>>,
}

fn citations(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
fn lower_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}
fn mentions(text: &[String], phrase: &str) -> bool {
    let parts = lower_words(phrase);
    !parts.is_empty() && text.windows(parts.len()).any(|p| p == parts)
}

fn eligible_sources(c: &Claim, scope: &Scope, restricted: &BTreeSet<String>) -> BTreeSet<String> {
    // A travel card also cites its origin and later return for the itinerary.
    // Neither can place a named person at the destination.
    let visit = c.context["destination_source_ids"].as_array();
    let window = c.context["first"]
        .as_str()
        .and_then(date)
        .zip(c.context["last"].as_str().and_then(date));
    c.source_ids
        .iter()
        .filter(|id| {
            scope.active.contains(*id)
                && !restricted.contains(*id)
                && visit.is_none_or(|_| {
                    citations(&c.context["destination_source_ids"]).any(|s| s == *id)
                })
                && window.is_none_or(|(first, last)| {
                    scope
                        .dates
                        .get(*id)
                        .and_then(|d| date(d))
                        .is_some_and(|d| first <= d && d <= last)
                })
        })
        .cloned()
        .collect()
}

fn supported_reading(
    c: &Claim,
    scope: &Scope,
    allowed: &BTreeSet<String>,
    names: &[(String, String)],
) -> bool {
    let finding = &c.context["synthesis"];
    let sources: Vec<_> = citations(&finding["source_ids"]).collect();
    if sources.is_empty() || sources.iter().any(|s| !allowed.contains(*s)) {
        return false;
    }
    if c.predicate == questions::KIND {
        return questions::evidence_for_reader(c)
            .ok()
            .is_some_and(|rows| questions::narrative::selected_rows(c, &rows).is_some());
    }
    let prose = finding["description"].as_str().unwrap_or("");
    if prose.is_empty() {
        return false;
    }
    let words = lower_words(prose);
    let mut named: Vec<_> = names
        .iter()
        .filter(|(_, name)| mentions(&words, name))
        .map(|(id, _)| id)
        .collect();
    if named.is_empty()
        && c.domain == "relationships"
        && ["they", "both", "pair"].iter().any(|s| mentions(&words, s))
    {
        named.extend(
            c.subjects
                .iter()
                .filter(|p| names.iter().any(|(id, _)| id == *p)),
        );
    }
    named.sort();
    named.dedup();
    let at_scene =
        |s: &str, who: &String| scope.attendance.get(s).is_some_and(|ids| ids.contains(who));
    if named
        .iter()
        .any(|who| !sources.iter().any(|s| at_scene(s, who)))
    {
        return false;
    }
    if named.len() > 1
        && ["together", "both pictured", "joint portrait"]
            .iter()
            .any(|s| mentions(&words, s))
        && !sources
            .iter()
            .any(|s| named.iter().all(|who| at_scene(s, who)))
    {
        return false;
    }

    // A related person appearing somewhere in another chapter cannot confer
    // a relationship, celebrant, ownership or residence on this particular claim.
    let narrow_roles = [
        "married",
        "marriage",
        "partners",
        "spouses",
        "siblings",
        "parents",
        "wife",
        "husband",
        "spouse",
        "partner",
        "mother",
        "father",
        "sibling",
        "sister",
        "brother",
        "daughter",
        "son",
        "birthday",
        "anniversary",
        "owner of",
        "owns",
        "lives at",
        "lived at",
        "moved to",
        "traveled together",
        "travelled together",
    ];
    let qualified = c.context["synthesis"]["narrative"]["authored"] == false;
    let role_scope = lower_words(&c.title);
    if !qualified
        && narrow_roles
            .iter()
            .any(|role| mentions(&words, role) && !mentions(&role_scope, role))
    {
        return false;
    }

    // Numerical dates in generated wording must be witnessed in the cited
    // evidence row (for aggregate bounds), or be an actual cited capture date.
    let mut cited_rows = Vec::new();
    if let Some(basis) = finding["narrative"]["basis"].as_array() {
        let Ok(ranked) = questions::evidence_for_reader(c) else {
            return false;
        };
        for r in basis {
            let Some(row) = r
                .as_str()
                .and_then(|id| id.strip_prefix('E'))
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| ranked.get(i))
            else {
                return false;
            };
            if !row.examples.iter().all(|id| sources.contains(&id.as_str())) {
                return false;
            }
            cited_rows.push(row.text.clone());
        }
    }
    // Counts combined in one clause need one source statement supporting that
    // combination. Dates and date ranges are checked separately below.
    if finding["narrative"]["authored"] == true {
        let numbers = |clause: &str| {
            clause
                .split(|c: char| !c.is_alphanumeric() && c != '-')
                .filter_map(|w| w.parse::<u64>().ok())
                .collect::<BTreeSet<_>>()
        };
        let supported: Vec<_> = cited_rows.iter().map(|r| numbers(r)).collect();
        for clause in prose.split(['.', ';', ',']) {
            let counts = numbers(clause);
            if counts.len() > 1 && !supported.iter().any(|row| counts.is_subset(row)) {
                return false;
            }
        }
    }
    let dates: Vec<_> = prose
        .split(|ch: char| !ch.is_ascii_digit() && ch != '-')
        .filter(|s| date(s).is_some())
        .collect();
    if dates.iter().any(|d| {
        !cited_rows.iter().any(|r| r.contains(d))
            && !sources
                .iter()
                .any(|s| scope.dates.get(*s).is_some_and(|v| v == d))
    }) {
        return false;
    }
    if dates.len() == 1
        && !named.is_empty()
        && finding["narrative"]["authored"] != false
        && (mentions(&words, "on") || mentions(&words, "pictured"))
    {
        for who in &named {
            if !sources
                .iter()
                .any(|s| scope.dates.get(*s).is_some_and(|v| v == dates[0]) && at_scene(s, who))
            {
                return false;
            }
        }
    }
    // Endpoints of different episodes must not become one continuous base period.
    if dates.len() >= 2
        && (mentions(&words, "from") || mentions(&words, "between"))
        && !cited_rows.is_empty()
        && !cited_rows
            .iter()
            .any(|r| r.contains(dates[0]) && r.contains(dates[1]))
    {
        return false;
    }
    true
}

pub(super) fn check(profile: &mut Profile, scope: &Scope, proposed: usize) -> anyhow::Result<()> {
    for c in profile
        .claims
        .iter()
        .filter(|c| c.predicate == questions::KIND)
    {
        c.comparison_context()?;
    }
    let restricted = profile
        .claims
        .iter()
        .filter(|c| c.sensitive)
        .flat_map(|c| c.source_ids.iter().cloned())
        .collect();
    let names: Vec<_> = profile
        .entities
        .iter()
        .filter(|e| e.kind == "person" && !e.label.starts_with("Unnamed group "))
        .map(|e| (e.id.clone(), e.label.clone()))
        .collect();
    let mut published = 0;
    let mut authored = 0;
    let mut narrowed = 0;
    let mut checked_rows = 0;
    let mut dropped_rows = 0;
    for c in &mut profile.claims {
        if c.review.is_some() || c.sensitive {
            continue;
        }
        let question = c.predicate == questions::KIND;
        let has_reading = c.context["synthesis"].is_object();
        if !has_reading && !question {
            continue;
        }
        let allowed = eligible_sources(c, scope, &restricted);
        if has_reading {
            if supported_reading(c, scope, &allowed, &names) {
                published += 1;
                authored += usize::from(c.context["synthesis"]["narrative"]["authored"] == true);
            } else {
                c.context.as_object_mut().unwrap().remove("synthesis");
                narrowed += 1;
            }
        }
        if question && let Some(rows) = c.context["evidence"].as_array_mut() {
            let before = rows.len();
            rows.retain(|r| {
                checked_rows += 1;
                let sources: BTreeSet<_> = citations(&r["sources"]).collect();
                !sources.is_empty()
                    && sources.iter().all(|s| allowed.contains(*s))
                    && citations(&r["examples"]).next().is_some()
                    && citations(&r["examples"]).all(|s| sources.contains(s))
            });
            dropped_rows += before - rows.len();
        }
    }
    // All reader and complete-report views use this same checked profile.
    profile.claims.retain(|c| {
        c.predicate != questions::KIND
            || c.review.is_some()
            || c.context["evidence"]
                .as_array()
                .is_some_and(|r| !r.is_empty())
    });
    profile.coverage["published_synthesis_findings"] = json!(published);
    profile.coverage["synthesis_audit"] = json!({"proposed_readings":proposed,"published_readings":published,"authored_comparisons":authored,"readings_narrowed_at_publication":narrowed,"comparison_evidence_rows_checked":checked_rows,"comparison_evidence_rows_dropped":dropped_rows});
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connected::new_claim;
    #[test]
    fn report_scope_checks_sources_attendance_relationships_and_episode_endpoints() {
        let scope = Scope {
            active: ["a".into(), "b".into(), "c".into()].into(),
            dates: [
                ("a".into(), "2018-01-01".into()),
                ("b".into(), "2018-01-02".into()),
                ("c".into(), "2022-02-01".into()),
            ]
            .into(),
            attendance: [
                ("a".into(), ["1".into()].into()),
                ("b".into(), ["2".into()].into()),
            ]
            .into(),
        };
        let names = vec![("1".into(), "Ann".into()), ("2".into(), "Jo".into())];
        let mut c = new_claim(
            "relationships",
            vec!["1".into(), "2".into()],
            "Recurring circle".into(),
            "".into(),
            "proposed interpretation",
            vec!["a".into(), "b".into(), "c".into()],
            &scope.dates,
        );
        c.context = json!({"first":"2018-01-01","last":"2022-02-01","evidence":[{"text":"A base begins 2018-01-01.","examples":["a"]},{"text":"A separate episode begins 2022-02-01.","examples":["c"]}]});
        let allowed = eligible_sources(&c, &scope, &BTreeSet::new());
        for (text, refs, ok) in [
            ("Ann and Jo visited separately.", json!(["a", "b"]), true),
            (
                "Ann and Jo were pictured together.",
                json!(["a", "b"]),
                false,
            ),
            ("They were pictured together.", json!(["a", "b"]), false),
            ("Jo was pictured here.", json!(["a"]), false),
            ("Ann and Jo are partners.", json!(["a", "b"]), false),
            ("Evidence at another place.", json!(["foreign"]), false),
        ] {
            c.context["synthesis"] = json!({"description":text,"source_ids":refs});
            assert_eq!(
                supported_reading(&c, &scope, &allowed, &names),
                ok,
                "{text}"
            );
        }
        c.context["synthesis"] = json!({"description":"One base from 2018-01-01 to 2022-02-01.","source_ids":["a","c"],"narrative":{"basis":["E1","E2"],"authored":true}});
        assert!(!supported_reading(&c, &scope, &allowed, &names));
        c.context["destination_source_ids"] = json!(["b", "c"]);
        c.context["last"] = json!("2018-12-01");
        assert_eq!(
            eligible_sources(&c, &scope, &BTreeSet::new()),
            ["b".into()].into()
        );
        assert!(eligible_sources(&c, &scope, &["b".into()].into()).is_empty());
    }
    #[test]
    fn evidence_selection_cannot_rewrite_negation_and_legacy_readings_do_not_republish() {
        let statement = "Robin and Morgan are not colleagues. Their relationship remains unclear.";
        let mut claim = new_claim(
            "relationships",
            vec!["robin".into(), "morgan".into()],
            "Robin and Morgan · Shared circle".into(),
            "Their relationship remains unclear.".into(),
            "proposed interpretation",
            vec!["a".into()],
            &BTreeMap::new(),
        );
        claim.id = "claim".into();
        claim.predicate = questions::KIND.into();
        claim.context = json!({"kind":questions::KIND,"section":"circle","priority":10,
            "evidence":[{"text":statement,"sources":["a"],"examples":["a"]}]});
        let packet = questions::packets(std::slice::from_ref(&claim), &BTreeMap::new())
            .unwrap()
            .remove(0);
        let contradicting = json!({"reading":"Robin and Morgan are colleagues.","basis":["E1"],"certainty":"observed pattern"});
        assert!(crate::reconcile::validate_and_resolve(&contradicting, &packet).is_err());
        let selected =
            crate::reconcile::validate_and_resolve(&json!({"basis":["E1"]}), &packet).unwrap();
        claim.context["synthesis"] = selected["findings"][0].clone();
        let scope = Scope {
            active: ["a".into()].into(),
            dates: BTreeMap::new(),
            attendance: [("a".into(), ["robin".into(), "morgan".into()].into())].into(),
        };
        let mut profile = Profile {
            version: "fixture".into(),
            revision: "fixture".into(),
            coverage: json!({}),
            entities: vec![],
            claims: vec![claim],
            facts: vec![],
            gaps: vec![],
        };
        check(&mut profile, &scope, 1).unwrap();
        assert_eq!(profile.coverage["published_synthesis_findings"], 1);
        assert_eq!(
            profile.coverage["synthesis_audit"]["authored_comparisons"],
            0
        );
        let (reader, _) = questions::render(&profile.claims, "sources.md").unwrap();
        assert!(reader.contains(statement));
        assert!(!reader.contains("Robin and Morgan are colleagues."));
        // Saved v5 prose can still be viewed in its immutable old artifact, but
        // neither the new audit nor direct new rendering publishes that prose.
        profile.claims[0].context["synthesis"] = json!({"description":"Robin and Morgan are colleagues.",
            "source_ids":["a"],"narrative":{"authored":true,"basis":["E1"],"certainty":"observed pattern"}});
        let (reader, _) = questions::render(&profile.claims, "sources.md").unwrap();
        assert!(!reader.contains("Robin and Morgan are colleagues."));
        check(&mut profile, &scope, 1).unwrap();
        assert!(profile.claims[0].context.get("synthesis").is_none());
        assert_eq!(
            profile.coverage["synthesis_audit"]["readings_narrowed_at_publication"],
            1
        );
        // A renamed required field cannot silently become zero evidence.
        profile.claims[0].context["evidence"][0]
            .as_object_mut()
            .unwrap()
            .remove("sources");
        assert!(questions::packets(&profile.claims, &BTreeMap::new()).is_err());
        assert!(questions::render(&profile.claims, "sources.md").is_err());
        assert!(check(&mut profile, &scope, 0).is_err());
    }
}
