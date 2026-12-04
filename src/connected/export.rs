use super::*;
use crate::{artifacts, store::WriteSession};
use std::fmt::Write;

pub(super) fn escape(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('*', "\\*")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn context_text(c: &Value, entities: &[Entity]) -> String {
    let mut lines = vec![];
    for p in c["context"]["people"].as_array().into_iter().flatten() {
        if let Some(e) = entities
            .iter()
            .find(|e| e.id == p["person"] && !e.label.starts_with("Unnamed group"))
        {
            lines.push(format!(
                "{}: {}",
                escape(&e.label),
                escape(p["method"].as_str().unwrap_or("Associated source"))
            ));
        }
    }
    for r in c["context"]["roles"].as_array().into_iter().flatten() {
        lines.push(format!(
            "{}{}",
            escape(r["label"].as_str().unwrap_or("Context")),
            r["period"]
                .as_str()
                .map(|p| format!(" ({})", escape(p)))
                .unwrap_or_default()
        ));
    }
    lines.join("; ")
}

fn synthesis_text(claim: &Value, source_file: &str) -> Option<String> {
    // Comparison cards render their engine-owned evidence below. Never revive
    // free-form prose from an older saved comparison during a new publication.
    if claim["predicate"] == questions::KIND {
        return None;
    }
    let finding = &claim["context"]["synthesis"];
    let description = escape(finding["description"].as_str()?);
    let citations = finding["source_ids"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, source)| {
            format!(
                "[Model source {}]({source_file}#source-{})",
                i + 1,
                &source[..24]
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    Some(format!("Model interpretation: {description} {citations}"))
}
#[derive(Serialize, Deserialize)]
pub(super) struct Publication {
    pub profile: Profile,
    pub reader: String,
    #[serde(default)]
    pub complete_reader: String,
    #[serde(default)]
    pub source_index: String,
    pub manifest: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader_cards: Option<Vec<questions::ReaderCard>>,
}

pub fn export(store: &Store) -> Result<Value> {
    export_prepared(store, || Ok(()))
}

fn export_prepared(store: &Store, mut before_commit: impl FnMut() -> Result<()>) -> Result<Value> {
    for _ in 0..3 {
        // Record the connection revision before taking the snapshot so any
        // intervening commit is detected, even before its first SELECT.
        let revision = store.revision_token()?;
        let snapshot = store.snapshot()?;
        let profile = build(store)?;
        let publication = prepare_profile(store, &profile)?;
        drop(snapshot);
        stage_profile(store, &publication)?;
        let body = serde_json::to_string(&publication)?;
        before_commit()?;
        let tx = store.edit()?;
        if store.revision_token()? != revision {
            tx.rollback()?;
            continue;
        }
        record_profile(&tx, &publication, &body)?;
        tx.commit()?;
        // Aliases are conveniences; readers use the committed publication.
        artifacts::refresh_alias(
            &store.root.join("connected-profile.md"),
            &publication.reader,
            &publication.manifest,
        )?;
        return Ok(publication.manifest);
    }
    anyhow::bail!(
        "Evidence changed repeatedly while exporting; retry after the current edits finish"
    )
}

/// Stage immutable artifacts and record their publication in the caller's session.
/// Rollback leaves the previous pointer and all of its files intact.
pub fn publish_profile(session: &WriteSession<'_>, profile: &Profile) -> Result<Value> {
    let store = session.store();
    let publication = prepare_profile(store, profile)?;
    stage_profile(store, &publication)?;
    record_profile(session, &publication, &serde_json::to_string(&publication)?)?;
    Ok(publication.manifest)
}

fn prepare_profile(store: &Store, profile: &Profile) -> Result<Publication> {
    let mut profile = profile.clone();
    questions::sanitize_for_publication(&mut profile)?;
    let previous = store
        .get("connected_latest")?
        .map(|id| store.derived_body(&id, Some("connected-profile")))
        .transpose()?
        .map(|body| serde_json::from_str::<Value>(&body))
        .transpose()?;
    render(
        &profile,
        previous.as_ref(),
        crate::workflow::pipeline::reviewed(store)?,
    )
}

fn stage_profile(store: &Store, publication: &Publication) -> Result<()> {
    for (field, body) in [
        ("reader_file", publication.reader.as_bytes()),
        ("complete_file", publication.complete_reader.as_bytes()),
        ("source_index_file", publication.source_index.as_bytes()),
    ] {
        artifacts::stage(
            &store
                .root
                .join(publication.manifest[field].as_str().unwrap()),
            body,
        )?;
    }
    Ok(())
}

fn record_profile(session: &WriteSession<'_>, publication: &Publication, body: &str) -> Result<()> {
    let id = publication.manifest["publication_id"]
        .as_str()
        .context("Publication has no ID")?;
    session.execute(
        "INSERT OR IGNORE INTO derived_plans(id,kind,revision,body) VALUES(?, 'connected-profile', ?, ?)",
        rusqlite::params![id, publication.profile.revision, body],
    )?;
    session.set("connected_latest", id)?;
    Ok(())
}

fn render(profile: &Profile, previous: Option<&Value>, reviewed: bool) -> Result<Publication> {
    for claim in &profile.claims {
        if claim.predicate == questions::KIND {
            claim.comparison_context()?;
        }
    }
    let report = serde_json::to_value(profile)?;
    let mut appendix = String::from("# Connected profile source index\n\n");
    let ids: BTreeSet<_> = profile
        .claims
        .iter()
        .flat_map(|c| c.source_ids.iter())
        .collect();
    for source in &ids {
        writeln!(
            appendix,
            "<a id=\"source-{}\"></a>\n\n## Source {}\n\nAsset `{}`\n",
            &source[..24],
            &source[..12],
            source
        )?;
    }
    let source_file = format!("connected-sources-{}.md", digest(appendix.as_bytes()));
    let mut complete = String::from(
        "# Complete connected profile\n\nEvery active review card, including unclassified places and visits. Document values retain their original attribution and uncertainty.\n\n",
    );
    for c in report["claims"].as_array().unwrap() {
        writeln!(
            complete,
            "## {}\n\n{} · {}\n\n{}\n\n{}\n",
            escape(c["title"].as_str().unwrap()),
            escape(c["period"].as_str().unwrap()),
            escape(c["status"].as_str().unwrap()),
            escape(
                c["best_guess"]["reason"]
                    .as_str()
                    .unwrap_or_else(|| c["detail"].as_str().unwrap())
            ),
            context_text(c, &profile.entities)
        )?;
        if c["predicate"] == questions::KIND {
            let claim: Claim = serde_json::from_value(c.clone())?;
            for row in claim.comparison_context()?.evidence {
                writeln!(complete, "{}", questions::evidence_line(&row, &source_file))?;
            }
            if let Some(alt) = c["alternatives"]
                .as_array()
                .and_then(|rows| rows.first())
                .and_then(Value::as_str)
            {
                writeln!(complete, "\n{}\n", escape(alt))?;
            }
        }
        if let Some(label) = c["best_guess"]["label"].as_str() {
            writeln!(
                complete,
                "**{}** · {} confidence\n",
                escape(label),
                escape(c["best_guess"]["strength"].as_str().unwrap_or("low"))
            )?;
        }
        if let Some(finding) = synthesis_text(c, &source_file) {
            writeln!(complete, "{finding}\n")?;
        }
        let links: Vec<_> = c["source_ids"]
            .as_array()
            .unwrap()
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "[Source {}]({source_file}#source-{})",
                    i + 1,
                    &s.as_str().unwrap()[..24]
                )
            })
            .collect();
        writeln!(complete, "{}\n", links.join(" · "))?;
    }
    let complete_file = format!("connected-complete-{}.md", digest(complete.as_bytes()));
    let mut text = String::from("# Your connected profile\n\n");
    writeln!(
        text,
        "Built from {} original image analyses, {} additional context analyses and {} saved OCR sources.\n",
        profile.coverage["image_observations"],
        profile.coverage["context_image_observations"],
        profile.coverage["saved_ocr_sources"]
    )?;
    if let Some(files) = profile.coverage.get("input_files") {
        writeln!(
            text,
            "Sampled from {} supported unique photos. {} videos and {} unsupported/unclassified files were skipped. Unsupported file types: {}.\n",
            files["supported_unique_photos"],
            files["skipped_videos"],
            files["skipped_unsupported_entries"],
            files["skipped_unsupported_types"]
        )?;
        if files["fine_location_ambiguous_sources"]
            .as_u64()
            .unwrap_or(0)
            > 0
        {
            writeln!(
                text,
                "{} sources have GPS readings that agree only at a broad regional scale. They do not support a specific home, workplace or school venue.\n",
                files["fine_location_ambiguous_sources"]
            )?;
        }
    }
    let owners: Vec<_> = profile
        .entities
        .iter()
        .filter(|e| e.owner)
        .map(|e| escape(&e.label))
        .collect();
    writeln!(
        text,
        "**Library owner:** {}.\n",
        if owners.is_empty() {
            "Unassigned".into()
        } else {
            owners.join(", ")
        }
    )?;
    writeln!(
        text,
        "[Open the complete profile]({complete_file}) for all {} review cards, including {} regions and all {} observed visits.\n",
        profile.claims.len(),
        profile.coverage["joint_context"]["regions"],
        profile.coverage["joint_context"]["represented_periods"]
    )?;
    let (narrative, reader_cards) = questions::render(&profile.claims, &source_file)?;
    let mut displayed = reader_cards.len();
    let has_narrative = !narrative.is_empty();
    text.push_str(&narrative);
    for domain in [
        "relationships",
        "places",
        "venues",
        "visits",
        "activities",
        "work_education",
        "important_dates",
        "life_events",
        "documents",
        "health",
    ] {
        let all_rows: Vec<_> = report["claims"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["domain"] == domain && c["predicate"] != questions::KIND)
            .filter(|c| {
                !has_narrative
                    || !c["fact_ids"].as_array().is_none_or(Vec::is_empty)
                    || c["review"].is_object()
                    || matches!(
                        c["predicate"].as_str(),
                        Some("stated_occasion" | "observed_occasion")
                    )
            })
            .collect();
        if has_narrative && all_rows.is_empty() {
            continue;
        }
        if domain == "important_dates" && all_rows.is_empty() && !reviewed {
            continue;
        }
        writeln!(text, "## {}\n", domain.replace('_', " "))?;
        let rows: Vec<_> = all_rows
            .iter()
            .copied()
            .filter(|c| {
                if domain == "places" {
                    c["context"]["kind"] != "region"
                } else if domain == "venues" {
                    c["status"] == "participant-confirmed"
                        || c["best_guess"]["label"]
                            .as_str()
                            .is_some_and(|s| !s.contains("unresolved"))
                } else if domain == "visits" {
                    c["context"]["people"].as_array().is_some_and(|ps| {
                        ps.iter().any(|p| {
                            p["verified_source_ids"]
                                .as_array()
                                .is_some_and(|s| !s.is_empty())
                        })
                    })
                } else {
                    true
                }
            })
            .collect();
        if rows.len() != all_rows.len() {
            writeln!(
                text,
                "{} total cards remain in the [complete collection]({complete_file}); unresolved places and visits are retained there.\n",
                all_rows.len()
            )?;
        }
        if rows.is_empty() {
            writeln!(text, "No supported claim from the saved sample yet.\n")?;
        }
        let limit = if domain == "life_events" { 6 } else { 8 };
        if rows.len() > limit {
            writeln!(
                text,
                "Showing {limit} of {} claims. Open this topic in the app for the rest.\n",
                rows.len()
            )?;
        }
        for c in rows.into_iter().take(limit) {
            displayed += 1;
            let best = &c["best_guess"];
            let heading = if let Some(label) = best["label"].as_str() {
                format!("{} — {}", c["title"].as_str().unwrap(), label)
            } else {
                c["title"].as_str().unwrap().into()
            };
            let status = if c["status"] == "participant-confirmed" {
                "confirmed by you".into()
            } else if let Some(strength) = best["strength"].as_str() {
                format!("{strength} confidence; best guess")
            } else {
                c["status"].as_str().unwrap().into()
            };
            writeln!(
                text,
                "- **{}** — *{}*. {} {}",
                escape(&heading),
                status,
                escape(
                    best["reason"]
                        .as_str()
                        .unwrap_or_else(|| c["detail"].as_str().unwrap())
                ),
                escape(c["period"].as_str().unwrap())
            )?;
            let context = context_text(c, &profile.entities);
            if !context.is_empty() {
                writeln!(text, "  {context}")?;
            }
            if let Some(finding) = synthesis_text(c, &source_file) {
                writeln!(text, "  {finding}")?;
            }
            writeln!(
                text,
                "  Attribution: {}. {} source groups after known copy links; independence is unverified.",
                escape(c["attribution"].as_str().unwrap()),
                c["support"]["source_groups_after_known_copy_links"]
            )?;
            if let Some(a) = c["alternatives"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
            {
                writeln!(text, "  Alternative: {}", escape(a))?;
            }
            let sources = if best["supporting_source_ids"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            {
                &best["supporting_source_ids"]
            } else {
                &c["source_ids"]
            };
            let links: Vec<_> = sources
                .as_array()
                .unwrap()
                .iter()
                .take(4)
                .enumerate()
                .map(|(i, s)| {
                    format!(
                        "[Source {}]({source_file}#source-{})",
                        i + 1,
                        &s.as_str().unwrap()[..24]
                    )
                })
                .collect();
            writeln!(text, "  {}\n", links.join(" · "))?;
        }
    }
    writeln!(text, "## What remains uncertain\n")?;
    if let Some(count) = profile.coverage["offline_ocr_sources"].as_u64() {
        writeln!(
            text,
            "- The offline English and Hindi fallback checked text on {count} photos. Its readings are provisional and traceable to the original photos.\n"
        )?;
    }
    if let Some(count) = profile.coverage["unreadable_archives"]
        .as_u64()
        .filter(|n| *n > 0)
    {
        writeln!(
            text,
            "- {count} selected ZIP parts could not be read. Coverage reflects the readable parts.\n"
        )?;
    }
    if let Some(phases) = profile.coverage["unavailable_phases"].as_array() {
        let phases = phases
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            text,
            "- These phases could not finish after automatic recovery: {phases}. The report uses the results that were saved.\n"
        )?;
    }
    if let Some(failed) = profile.coverage["context_discovery"]["image_failed"]
        .as_u64()
        .filter(|n| *n > 0)
    {
        writeln!(
            text,
            "- {failed} additional context images could not be described. Their metadata may still inform geographic and calendar counts."
        )?;
    }
    if profile.coverage["used_embedded_metadata_fallback"] == true {
        writeln!(
            text,
            "- Some photos use embedded metadata and sidecars because the native metadata worker stopped.\n"
        )?;
    }
    if let Some(failed) = profile.coverage["image_preview"]["failed"]
        .as_u64()
        .filter(|n| *n > 0)
    {
        writeln!(
            text,
            "- {failed} image previews failed before face review. The main sample used the available scouting evidence.\n"
        )?;
    }
    let faces = &profile.coverage["native_work"]["stages"]["faces"];
    if faces["failed"].as_u64().unwrap_or(0) + faces["pending"].as_u64().unwrap_or(0) > 0 {
        writeln!(
            text,
            "- Native analysis is incomplete: {} face requests failed; missing, failed and excluded requests are counted separately in the saved coverage audit. Person and companion findings may be incomplete.\n",
            profile.coverage["native_face_failed_requests"]
        )?;
    }
    writeln!(
        text,
        "- Best guesses are ranked interpretations, with qualitative confidence rather than calibrated probabilities. Locality names come from the bundled GeoNames database (CC BY 4.0); nearby cities do not identify exact addresses.\n"
    )?;
    if let Some(failed) = profile.coverage["native_ocr_failed_requests"]
        .as_u64()
        .filter(|count| *count > 0)
    {
        writeln!(
            text,
            "- {failed} original OCR requests failed, leaving less text evidence for those photos."
        )?;
    }
    let crop_failed = profile.coverage["crop_verification_failed_requests"]
        .as_u64()
        .unwrap_or(0);
    let crop_unchecked = profile.coverage["native_work"]["stages"]["ocr-verify"]["unchecked"]
        .as_u64()
        .unwrap_or(0);
    if crop_failed + crop_unchecked > 0 {
        writeln!(
            text,
            "- {crop_failed} optional text crop checks failed and {crop_unchecked} were skipped. The original OCR was retained for those crops."
        )?;
    }
    for gap in &profile.gaps {
        writeln!(text, "- {gap}")?;
    }
    let comparison = if let Some(old) = previous {
        if old["profile"]["version"] == VERSION {
            old["manifest"]["previous_profile_comparison"].clone()
        } else {
            let previous_trips: Vec<_> = old["profile"]["claims"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["predicate"] == "trip_candidate")
                .collect();
            let retained = previous_trips
                .iter()
                .filter(|old| {
                    profile.claims.iter().any(|c| {
                        c.context["kind"] == "visit"
                            && c.context["place_id"] == old["subjects"][0]
                            && c.period == old["period"]
                    })
                })
                .count();
            json!({"compared_revision":old["profile"]["revision"],"previous_trip_episodes":previous_trips.len(),"represented_trip_episodes":retained,"unmatched_trip_episodes":previous_trips.len()-retained,"meaning":"Episodes retained regardless of revised trip/base interpretation; changed or excluded sources may require review"})
        }
    } else {
        Value::Null
    };
    let reader_file = format!("connected-profile-{}.md", digest(text.as_bytes()));
    let mut manifest = json!({"version":VERSION,"revision":profile.revision,"reader_file":reader_file,"sha256":digest(text.as_bytes()),"complete_file":complete_file,"complete_sha256":digest(complete.as_bytes()),"previous_profile_comparison":comparison,"source_index_sha256":digest(appendix.as_bytes()),"source_index_file":source_file,"source_ids":ids,"coverage":profile.coverage,"claims":profile.claims.len(),"displayed_claims":displayed,"private_values_included":true,"reader_cards_sha256":digest(&serde_json::to_vec(&reader_cards)?),"local_only":true});
    // Separate publication identity from evidence identity: rendering may change
    // while the underlying profile revision remains the same.
    manifest["publication_id"] = json!(format!(
        "publication-{}",
        digest(&serde_json::to_vec(&(profile, &manifest))?)
    ));
    Ok(Publication {
        profile: profile.clone(),
        reader_cards: Some(reader_cards),
        reader: text,
        complete_reader: complete,
        source_index: appendix,
        manifest,
    })
}

#[cfg(test)]
mod transaction_tests {
    use super::*;

    #[test]
    fn preparation_allows_other_writers_and_retries_the_changed_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path()).unwrap();
        let inventory = crate::model::Inventory {
            format: crate::model::FORMAT.into(),
            run_id: store.run_id.clone(),
            snapshot: "fixture".into(),
            complete: true,
            coverage: Default::default(),
            assets: vec![],
            issues: vec![],
        };
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO snapshots VALUES('fixture',?)",
                    [serde_json::to_string(&inventory)?],
                )?;
                tx.set("inventory", "fixture")
            })
            .unwrap();
        let other = Store::open_live(root.path()).unwrap();
        let mut calls = 0;
        let result = export_prepared(&store, || {
            calls += 1;
            if calls == 1 {
                // This would time out if rendering/staging still held the writer.
                other.write(|tx| tx.set("concurrent-review", "saved"))?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            calls, 2,
            "The first prepared snapshot must not be committed"
        );
        assert_eq!(
            store.get("connected_latest").unwrap().unwrap(),
            result["publication_id"]
        );
        assert_eq!(
            store.get("concurrent-review").unwrap().as_deref(),
            Some("saved")
        );
    }
}
