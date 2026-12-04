//! Attachment to already reviewed people uses only the reference photos that
//! existed at their last explicit identity edit.
use super::person;
use crate::{
    face_clustering::{AVERAGE, STRONG},
    scouting::{Face, Person, Rejection, conflicts, cosine},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const SUPPORTING_SIMILARITY: f64 = 0.50;
const RIVAL_MARGIN: f64 = 0.04;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MatchPolicy {
    #[default]
    Legacy,
    ReviewedReferences,
}

impl MatchPolicy {
    pub(super) fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
}

pub(super) struct MatchReferences<'a> {
    pub reviewed_faces: &'a BTreeSet<String>,
    previous_faces: BTreeSet<String>,
}

impl<'a> MatchReferences<'a> {
    pub(super) fn for_policy(
        policy: MatchPolicy,
        people: &[Person],
        reviewed_faces: &'a BTreeSet<String>,
    ) -> Option<Self> {
        if policy.is_legacy() {
            return None;
        }
        Some(Self {
            reviewed_faces,
            previous_faces: people
                .iter()
                .flat_map(|p| p.faces.iter().map(|f| f.id.clone()))
                .collect(),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Candidate {
    person: String,
    average: f64,
    strongest: f64,
    hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supporting_similarity: Option<f64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Decision {
    pub face: String,
    pub person: String,
    pub outcome: String,
    candidates: Vec<Candidate>,
}

struct Scored {
    candidate: Candidate,
    identified: bool,
    rival: f64,
}

impl Scored {
    fn average_match(&self) -> bool {
        self.candidate.average >= AVERAGE && self.candidate.strongest >= STRONG
    }

    fn corroborated_score(&self) -> Option<f64> {
        let supporting = self.candidate.supporting_similarity?;
        (self.identified
            && !self.candidate.hidden
            && self.candidate.strongest >= STRONG
            && supporting >= SUPPORTING_SIMILARITY)
            .then_some((self.candidate.strongest + supporting) / 2.0)
    }
}

fn score(
    group: &Person,
    face: &Face,
    hidden: &BTreeSet<String>,
    quarantined: &BTreeSet<String>,
    excluded: &BTreeSet<String>,
    references: Option<&MatchReferences>,
) -> Option<Scored> {
    let identified = references.is_some() && (group.label.is_some() || group.owner);
    let mut total = 0.0;
    let mut count = 0;
    let mut strongest: f64 = -1.0;
    let mut rival: f64 = -1.0;
    let mut photo_scores = BTreeMap::<&str, f64>::new();
    for anchor in &group.faces {
        if excluded.contains(&anchor.asset)
            || quarantined.contains(&anchor.id)
            || (identified && !references.unwrap().reviewed_faces.contains(&anchor.id))
        {
            continue;
        }
        let similarity = cosine(&anchor.embedding, &face.embedding);
        if !similarity.is_finite() {
            continue;
        }
        total += similarity;
        count += 1;
        strongest = strongest.max(similarity);
        if references.is_some_and(|r| r.previous_faces.contains(&anchor.id)) {
            rival = rival.max(similarity);
        }
        if identified {
            photo_scores
                .entry(&anchor.asset)
                .and_modify(|v| *v = v.max(similarity))
                .or_insert(similarity);
        }
    }
    if count == 0 {
        return None;
    }
    let mut photos: Vec<_> = photo_scores.into_values().collect();
    photos.sort_unstable_by(|a, b| b.total_cmp(a));
    Some(Scored {
        candidate: Candidate {
            person: group.id.clone(),
            average: total / count as f64,
            strongest,
            hidden: group.faces.iter().any(|f| hidden.contains(&f.id)),
            supporting_similarity: photos.get(1).copied(),
        },
        rival,
        identified,
    })
}

pub(super) fn attach(
    persons: &mut Vec<Person>,
    face: Face,
    hidden: &BTreeSet<String>,
    quarantined: &mut BTreeSet<String>,
    excluded: &BTreeSet<String>,
    rejected: &[Rejection],
    references: Option<&MatchReferences>,
) -> Decision {
    let scores: Vec<_> = if excluded.contains(&face.asset) {
        Vec::new()
    } else {
        persons
            .iter()
            .filter(|p| {
                !p.faces.iter().any(|f| f.asset == face.asset)
                    && !conflicts(&p.faces, std::slice::from_ref(&face), rejected)
            })
            .filter_map(|p| score(p, &face, hidden, quarantined, excluded, references))
            .collect()
    };
    let average_matches: Vec<_> = scores.iter().filter(|row| row.average_match()).collect();
    let suppressed = average_matches.iter().any(|row| row.candidate.hidden);
    let clears_rivals = |choice: &Scored, similarity: f64| {
        scores
            .iter()
            .filter(|other| other.candidate.person != choice.candidate.person)
            .all(|other| similarity - other.rival >= RIVAL_MARGIN)
    };
    // A close competing group present when the batch began blocks a name.
    // Tentative groups formed in this batch do not outweigh reviewed photos.
    let reviewed_match = (!suppressed)
        .then(|| {
            scores
                .iter()
                .filter(|row| {
                    row.corroborated_score()
                        .is_some_and(|similarity| clears_rivals(row, similarity))
                })
                .max_by(|a, b| {
                    a.corroborated_score()
                        .unwrap()
                        .total_cmp(&b.corroborated_score().unwrap())
                })
        })
        .flatten();
    let average_match = match average_matches.as_slice() {
        [only] if !only.identified || clears_rivals(only, only.candidate.strongest) => Some(*only),
        _ => None,
    };
    let matched = reviewed_match.or(average_match);
    let mut candidates: Vec<_> = scores
        .iter()
        .filter(|row| row.average_match() || row.corroborated_score().is_some())
        .map(|row| row.candidate.clone())
        .collect();
    candidates.sort_by(|a, b| a.person.cmp(&b.person));
    let fid = face.id.clone();
    if let Some(matched) = matched {
        let target = matched.candidate.person.clone();
        persons
            .iter_mut()
            .find(|p| p.id == target)
            .unwrap()
            .faces
            .push(face);
        return Decision {
            face: fid,
            person: target,
            outcome: "attached".into(),
            candidates,
        };
    }

    // Unresolved faces remain reversible, including ambiguous faces that
    // could belong to a group the participant already dismissed.
    if suppressed {
        quarantined.insert(fid.clone());
    }
    let p = person(vec![face]);
    let target = p.id.clone();
    persons.push(p);
    Decision {
        face: fid,
        person: target,
        outcome: if suppressed {
            "hidden_ambiguity"
        } else if candidates.is_empty() {
            "new_identity"
        } else {
            "ambiguous"
        }
        .into(),
        candidates,
    }
}
