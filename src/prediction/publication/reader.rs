//! Presentation only: no analytical input, membership or source mutations.
use crate::prediction::{DossierEntity, Prediction, SubjectKind};
use anyhow::Result;
use std::{collections::BTreeSet, fmt::Write};
pub(super) const VERSION: &str = "dossier-reader-3";

pub(super) fn render_owner(
    entities: &[DossierEntity],
    predictions: &[Prediction],
    animals: &[crate::prediction::animal_domain::AnimalCard],
    scope: &crate::prediction::scope::DossierScope,
) -> Result<String> {
    let Some(owner) = &scope.owner else {
        return Ok("# Your dossier\n\nMark yourself as ‘This is me’ in People to create your dossier. Name the people and animals you want included.\n".into());
    };
    let name = entities
        .iter()
        .find(|e| e.subject == *owner)
        .map(|e| e.display_label.as_str())
        .unwrap_or("You");
    let mut text = format!(
        "# Dossier for {}\n\nBased on saved local evidence about you and your named connections.\n\n",
        escaped(name)
    );
    for (domain, heading) in [
        ("relationships", "People"),
        ("places", "Places"),
        ("work_education", "Work and education"),
        ("travel", "Travel"),
        ("dates", "Dates"),
        ("identity", "Identity"),
        ("animals", "Animal connections"),
    ] {
        let rows: Vec<_> = predictions
            .iter()
            .filter(|p| p.domain == domain && !p.wording.is_empty())
            .collect();
        if rows.is_empty() {
            continue;
        }
        writeln!(text, "## {heading}\n")?;
        for prediction in rows {
            let labels = prediction
                .subjects
                .iter()
                .filter(|s| s.id != owner.id)
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| escaped(&e.display_label))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- **{}**{} — {}",
                escaped(&prediction.wording),
                if labels.is_empty() {
                    String::new()
                } else {
                    format!(" · {labels}")
                },
                escaped(&prediction.detail)
            )?;
            writeln!(
                text,
                "  Prediction `{}`; sources: {}.\n",
                prediction.id,
                prediction
                    .source_examples
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    if !animals.is_empty() {
        writeln!(text, "## Named animals\n")?;
        for animal in animals {
            writeln!(
                text,
                "- **{}** — {} saved sightings.\n",
                escaped(&animal.display_label),
                animal.occurrences.len()
            )?;
        }
    }
    if predictions.is_empty() {
        writeln!(
            text,
            "No supported findings about you in the examined evidence yet.\n"
        )?;
    }
    Ok(text)
}

fn escaped(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
        .replace('\\', "\\\\")
        .replace('*', "\\*")
        .replace('[', "\\[")
        .replace('<', "&lt;")
}
pub(super) fn render(entities: &[DossierEntity], predictions: &[Prediction]) -> Result<String> {
    let mut text = String::from(
        "# Library Atlas dossier\n\nAutomatically generated predictions from saved local evidence.\n\n",
    );
    let mut covered = BTreeSet::new();
    for person in entities
        .iter()
        .filter(|e| e.subject.kind == SubjectKind::Person)
    {
        writeln!(text, "## {}\n", escaped(&person.display_label))?;
        let findings: Vec<_> = predictions
            .iter()
            .filter(|p| p.subjects.contains(&person.subject) && !p.wording.is_empty())
            .collect();
        if findings.is_empty() {
            writeln!(
                text,
                "No supported findings in the examined evidence yet.\n"
            )?;
        }
        for p in findings {
            covered.insert(&p.id);
            let names = p
                .subjects
                .iter()
                .filter(|s| s.id != person.subject.id)
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| escaped(&e.display_label))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- **{}** — {}. {}",
                escaped(&p.wording),
                names,
                escaped(&p.detail)
            )?;
            writeln!(
                text,
                "  Prediction `{}`; sources: {}.\n",
                p.id,
                p.source_examples
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    // A source-backed finding can concern only an organization, place, animal
    // or document subject. Preserve it even when no person owns a section.
    let remaining: Vec<_> = predictions
        .iter()
        .filter(|p| !p.wording.is_empty() && !covered.contains(&p.id))
        .collect();
    if !remaining.is_empty() {
        writeln!(text, "## Other supported findings\n")?;
        for p in remaining {
            let names = p
                .subjects
                .iter()
                .filter_map(|s| entities.iter().find(|e| e.subject == *s))
                .map(|e| escaped(&e.display_label))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                text,
                "- **{}** — {}. {}",
                escaped(&p.wording),
                names,
                escaped(&p.detail)
            )?;
            writeln!(
                text,
                "  Prediction `{}`; sources: {}.\n",
                p.id,
                p.source_examples
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prediction::{EntityOrigin, SubjectRef};

    fn fixture() -> (Vec<DossierEntity>, Prediction) {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../contracts/predictive-dossier-v1.fixture.json"
        ))
        .unwrap();
        let prediction: Prediction =
            serde_json::from_value(fixture["predictions"][0].clone()).unwrap();
        let entities = prediction
            .subjects
            .iter()
            .map(|subject| entity(subject.clone()))
            .collect();
        (entities, prediction)
    }
    fn entity(subject: SubjectRef) -> DossierEntity {
        DossierEntity {
            display_label: subject.id.clone(),
            subject,
            entity_revision: "fictional".into(),
            aliases: vec![],
            origin: EntityOrigin::Documentary,
            owner: false,
            source_subject_links: Default::default(),
            thumbnail_source: None,
            distinct_days: 0,
            coverage: Default::default(),
        }
    }
    #[test]
    fn personless_findings_keep_labels_and_source_citations() {
        let (_, mut p) = fixture();
        let subject = SubjectRef {
            kind: SubjectKind::Organization,
            id: "Fictional <Cooperative>".into(),
            generation: "fictional".into(),
            membership_revision: None,
        };
        p.subjects = vec![subject.clone()];
        p.wording = "Organization identity".into();
        let reader = render(&[entity(subject)], std::slice::from_ref(&p)).unwrap();
        assert!(reader.contains("## Other supported findings"));
        assert!(reader.contains("Fictional &lt;Cooperative>"));
        assert!(reader.contains("**Organization identity**"));
        assert!(reader.contains(&format!("Prediction `{}`", p.id)));
        assert!(reader.contains("`source-a`"));
    }
    #[test]
    fn person_sections_are_preserved_without_duplicating_covered_findings() {
        let (entities, p) = fixture();
        let reader = render(&entities, std::slice::from_ref(&p)).unwrap();
        assert!(reader.contains("## p1\n") && reader.contains("## p2\n"));
        assert_eq!(reader.matches(&format!("Prediction `{}`", p.id)).count(), 2);
        assert!(!reader.contains("## Other supported findings"));
        let mut standalone = p.clone();
        standalone.id = "standalone".into();
        standalone.subjects = vec![];
        let mixed = render(&entities, &[p, standalone]).unwrap();
        assert!(mixed.starts_with(&reader));
        assert_eq!(mixed.matches("Prediction `standalone`").count(), 1);
        assert_eq!(
            render(&[], &[]).unwrap(),
            "# Library Atlas dossier\n\nAutomatically generated predictions from saved local evidence.\n\n"
        );
    }
}
