//! Development clustering calibrated from accepted review links. Average linkage
//! tolerates a weak view; a strong pair and same-image/feedback guards limit chaining.
use crate::scouting::{Face, Person, cosine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const VERSION: &str = "development-average-link-1";
pub const AVERAGE: f64 = 0.45;
pub const STRONG: f64 = 0.55;

/// Similarity sums between two sets of faces, kept separately for all faces
/// and for clear faces only, so they stay exact when groups merge.
#[derive(Clone, Copy, Default)]
struct Score {
    all: f64,
    clear: f64,
    strongest_all: f64,
    strongest_clear: f64,
}
/// (all faces, clear faces) in one set.
type Size = (usize, usize);
struct Link {
    average: f64,
    strongest: f64,
    /// The average this pair must reach.
    floor: f64,
}
impl Score {
    /// A tiny or blurred face joins a group on trust, so it must not then pull
    /// that group towards another: clear faces alone decide whenever both sides
    /// have one. A side with no clear face needs the strong average instead.
    fn link(&self, a: Size, b: Size) -> Link {
        if a.1 > 0 && b.1 > 0 {
            Link {
                average: self.clear / (a.1 * b.1) as f64,
                strongest: self.strongest_clear,
                floor: AVERAGE,
            }
        } else {
            Link {
                average: self.all / (a.0 * b.0) as f64,
                strongest: self.strongest_all,
                floor: if a.0 == a.1 && b.0 == b.1 {
                    AVERAGE
                } else {
                    STRONG
                },
            }
        }
    }
    fn plus(self, other: Score) -> Score {
        Score {
            all: self.all + other.all,
            clear: self.clear + other.clear,
            strongest_all: self.strongest_all.max(other.strongest_all),
            strongest_clear: self.strongest_clear.max(other.strongest_clear),
        }
    }
}
fn size(faces: &[Face]) -> Size {
    (
        faces.len(),
        faces.iter().filter(|f| !f.low_quality()).count(),
    )
}
fn score(a: &[Face], b: &[Face]) -> Score {
    let mut out = Score {
        strongest_all: -1.0,
        strongest_clear: -1.0,
        ..Score::default()
    };
    for left in a {
        for right in b {
            let s = cosine(&left.embedding, &right.embedding);
            out.all += s;
            out.strongest_all = out.strongest_all.max(s);
            if !left.low_quality() && !right.low_quality() {
                out.clear += s;
                out.strongest_clear = out.strongest_clear.max(s);
            }
        }
    }
    out
}
pub fn accepts(a: &[Face], b: &[Face]) -> bool {
    let s = score(a, b).link(size(a), size(b));
    s.average >= s.floor
        && s.strongest >= STRONG
        && !a.iter().any(|x| b.iter().any(|y| x.asset == y.asset))
}
#[derive(Clone)]
struct Group {
    members: Vec<usize>,
    size: Size,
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
                size: size(&p.faces),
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
                let s = scores[a][b].link(left.size, right.size);
                if s.average < s.floor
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
        left.members.extend(right.members);
        left.size = (left.size.0 + right.size.0, left.size.1 + right.size.1);
        left.assets.extend(right.assets);
        left.anchors += right.anchors;
        for c in 0..n {
            if c == a || groups[c].is_none() {
                continue;
            }
            let s = scores[a][c].plus(scores[b][c]);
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
    // Cluster clear faces first; each tiny/blurred face then joins at most one
    // existing group on a strong average match, so it cannot chain groups.
    let (poor, faces): (Vec<Face>, Vec<Face>) = faces.into_iter().partition(Face::low_quality);
    let mut groups = initial_clear(faces);
    // Each poor face is measured against the clear faces only, so a group can
    // take several of them without the earlier ones shifting the match.
    let clear = groups.clone();
    for face in poor {
        let one = std::slice::from_ref(&face);
        let best = clear
            .iter()
            .enumerate()
            .filter(|(i, _)| !groups[*i].iter().any(|f| f.asset == face.asset))
            .map(|(i, group)| (score(one, group).all / group.len() as f64, i))
            .filter(|(average, _)| *average >= STRONG)
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        match best {
            Some((_, i)) => groups[i].push(face),
            None => groups.push(vec![face]),
        }
    }
    groups
}
fn initial_clear(faces: Vec<Face>) -> Vec<Vec<Face>> {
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
