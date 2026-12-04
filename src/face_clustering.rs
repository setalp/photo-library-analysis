//! Development clustering calibrated from accepted review links. Average linkage
//! tolerates a weak view; a strong pair and same-image/feedback guards limit chaining.
use crate::scouting::{Face, Person, cosine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const VERSION: &str = "development-average-link-1";
pub const AVERAGE: f64 = 0.45;
pub const STRONG: f64 = 0.55;

#[derive(Clone, Copy, Default)]
struct Score {
    average: f64,
    strongest: f64,
}
fn score(a: &[Face], b: &[Face]) -> Score {
    let mut total = 0.0;
    let mut strongest: f64 = -1.0;
    for left in a {
        for right in b {
            let s = cosine(&left.embedding, &right.embedding);
            total += s;
            strongest = strongest.max(s);
        }
    }
    Score {
        average: total / (a.len() * b.len()) as f64,
        strongest,
    }
}
pub fn accepts(a: &[Face], b: &[Face]) -> bool {
    let s = score(a, b);
    s.average >= AVERAGE
        && s.strongest >= STRONG
        && !a.iter().any(|x| b.iter().any(|y| x.asset == y.asset))
}
#[derive(Clone)]
struct Group {
    members: Vec<usize>,
    count: usize,
    assets: BTreeSet<String>,
    anchors: usize,
    fixed: bool,
}
fn clusters(people: &[Person], protect: bool) -> Vec<Vec<usize>> {
    let n = people.len();
    let mut groups: Vec<Option<Group>> = people
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Some(Group {
                members: vec![i],
                count: p.faces.len(),
                assets: p.faces.iter().map(|f| f.asset.clone()).collect(),
                anchors: usize::from(
                    protect && (p.label.is_some() || p.owner || p.basis.starts_with("participant")),
                ),
                fixed: protect
                    && (p.basis == "participant-split" || p.basis == "participant-rejection"),
            })
        })
        .collect();
    let mut scores = vec![vec![Score::default(); n]; n];
    for a in 0..n {
        for b in 0..a {
            scores[a][b] = score(&people[a].faces, &people[b].faces);
            scores[b][a] = scores[a][b];
        }
    }
    loop {
        let mut best: Option<(f64, usize, usize)> = None;
        for a in 0..n {
            let Some(left) = &groups[a] else { continue };
            if left.fixed {
                continue;
            }
            for b in a + 1..n {
                let Some(right) = &groups[b] else { continue };
                let s = scores[a][b];
                if s.average < AVERAGE
                    || s.strongest < STRONG
                    || right.fixed
                    || left.anchors + right.anchors > 1
                    || !left.assets.is_disjoint(&right.assets)
                {
                    continue;
                }
                if left.members.iter().any(|&i| {
                    right.members.iter().any(|&j| {
                        people[i].different_from.contains(&people[j].id)
                            || people[j].different_from.contains(&people[i].id)
                    })
                }) {
                    continue;
                }
                if best.is_none_or(|(value, _, _)| s.average > value) {
                    best = Some((s.average, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        let right = groups[b].take().unwrap();
        let left = groups[a].as_mut().unwrap();
        let (na, nb) = (left.count as f64, right.count as f64);
        left.members.extend(right.members);
        left.count += right.count;
        left.assets.extend(right.assets);
        left.anchors += right.anchors;
        for c in 0..n {
            if c == a || groups[c].is_none() {
                continue;
            }
            let s = Score {
                average: (scores[a][c].average * na + scores[b][c].average * nb) / (na + nb),
                strongest: scores[a][c].strongest.max(scores[b][c].strongest),
            };
            scores[a][c] = s;
            scores[c][a] = s;
        }
    }
    groups
        .into_iter()
        .flatten()
        .map(|mut g| {
            g.members.sort_unstable();
            g.members
        })
        .collect()
}
pub fn initial(faces: Vec<Face>) -> Vec<Vec<Face>> {
    let people: Vec<Person> = faces
        .into_iter()
        .map(|face| Person {
            id: face.id.clone(),
            label: None,
            owner: false,
            faces: vec![face],
            distinct_assets: 1,
            basis: VERSION.into(),
            different_from: vec![],
        })
        .collect();
    clusters(&people, false)
        .into_iter()
        .map(|indices| {
            indices
                .into_iter()
                .flat_map(|i| people[i].faces.clone())
                .collect()
        })
        .collect()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub person: String,
    pub faces: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Merge {
    pub keep: String,
    pub members: Vec<Member>,
}
pub fn plan(people: &[Person]) -> Vec<Merge> {
    let mut people = people.to_vec();
    people.sort_by(|a, b| a.id.cmp(&b.id));
    clusters(&people, true)
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|g| {
            let keep = g
                .iter()
                .find(|&&i| {
                    people[i].label.is_some()
                        || people[i].owner
                        || people[i].basis.starts_with("participant")
                })
                .copied()
                .unwrap_or(g[0]);
            Merge {
                keep: people[keep].id.clone(),
                members: g
                    .into_iter()
                    .map(|i| {
                        let mut faces: Vec<_> =
                            people[i].faces.iter().map(|f| f.id.clone()).collect();
                        faces.sort();
                        Member {
                            person: people[i].id.clone(),
                            faces,
                        }
                    })
                    .collect(),
            }
        })
        .collect()
}
