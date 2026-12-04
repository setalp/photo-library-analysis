use super::*;

pub(super) fn aliases(packet: &Packet) -> BTreeMap<String, String> {
    packet
        .assets
        .iter()
        .enumerate()
        .map(|(i, id)| (format!("S{}", i + 1), id.clone()))
        .collect()
}
pub fn validate_and_resolve(body: &Value, packet: &Packet) -> Result<Value> {
    if packet.body["contract"] == crate::connected::questions::narrative::CONTRACT {
        return crate::connected::questions::narrative::resolve(body, packet);
    }
    let aliases = aliases(packet);
    let mut checked = validate(body, &aliases.keys().cloned().collect::<Vec<_>>())?;
    if packet.body["claim_id"].is_string() {
        ensure!(
            checked["findings"]
                .as_array()
                .is_some_and(|rows| rows.len() <= 1),
            "Expected one finding for this profile question"
        );
        for finding in checked["findings"].as_array_mut().into_iter().flatten() {
            if let Some(alternatives) = finding["alternatives"].as_array_mut() {
                // Source aliases are citations, not candidate explanations.
                alternatives.retain(|s| {
                    s.as_str().is_some_and(|text| {
                        text.split_whitespace()
                            .filter(|word| word.chars().any(char::is_alphabetic))
                            .count()
                            >= 3
                    })
                });
            }
        }
    }
    for finding in checked["findings"].as_array_mut().into_iter().flatten() {
        for field in ["source_ids", "conflicting_source_ids"] {
            for id in finding[field].as_array_mut().into_iter().flatten() {
                *id = json!(aliases[id.as_str().context("Invalid source alias")?]);
            }
        }
    }
    validate(&checked, &packet.assets)
}
pub fn validate(body: &Value, allowed: &[String]) -> Result<Value> {
    ensure!(
        body.as_object().is_some_and(|m| m.len() == 2
            && m.contains_key("findings")
            && m.contains_key("limitations")),
        "Unexpected reconciliation fields"
    );
    let findings = body["findings"].as_array().context("Missing findings")?;
    let limits = body["limitations"]
        .as_array()
        .context("Missing limitations")?;
    ensure!(
        findings.len() <= 3 && limits.len() <= 3,
        "Reconciliation exceeds its output budget"
    );
    let fields = [
        "description",
        "status",
        "source_ids",
        "conflicting_source_ids",
        "alternatives",
    ];
    for row in findings {
        ensure!(
            row.as_object().is_some_and(
                |m| m.len() == fields.len() && fields.iter().all(|f| m.contains_key(*f))
            ),
            "Unexpected finding fields"
        );
        let description = row["description"]
            .as_str()
            .context("Missing finding description")?;
        ensure!(
            !description.trim().is_empty() && description.chars().count() <= 320,
            "Invalid finding length"
        );
        let status = row["status"].as_str().unwrap_or("");
        ensure!(
            [
                "source_description",
                "tentative_hypothesis",
                "unresolved",
                "contradicted"
            ]
            .contains(&status),
            "Unknown finding status"
        );
        for key in ["source_ids", "conflicting_source_ids"] {
            let references = row[key].as_array().context("Missing source references")?;
            ensure!(
                references.len() <= 8
                    && references
                        .iter()
                        .all(|r| r.as_str().is_some_and(|id| allowed.iter().any(|a| a == id))),
                "Finding cites evidence outside its packet"
            );
        }
        ensure!(
            status == "unresolved" || !row["source_ids"].as_array().unwrap().is_empty(),
            "A specific finding needs original source evidence"
        );
        let alternatives = row["alternatives"]
            .as_array()
            .context("Missing alternatives")?;
        ensure!(
            alternatives.len() <= 2
                && alternatives
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| s.chars().count() <= 180)),
            "Invalid alternatives"
        );
    }
    ensure!(
        limits.iter().all(|v| v
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.chars().count() <= 200)),
        "Invalid limitations"
    );
    Ok(body.clone())
}
