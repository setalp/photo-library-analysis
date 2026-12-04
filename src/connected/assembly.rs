use super::*;

pub(super) fn assemble_evidence(store: &Store) -> Result<(Profile, synthesis_audit::Scope)> {
    let reviewed = crate::workflow::pipeline::reviewed(store)?;
    let _snapshot = store.snapshot()?;
    let inv = evidence::active_inventory(store)?;
    let active: BTreeSet<_> = inv.assets.iter().map(|a| a.id.clone()).collect();
    let dates: BTreeMap<_, _> = inv
        .assets
        .iter()
        .filter(|a| !a.date_conflict)
        .filter_map(|a| a.capture_day.as_ref().map(|d| (a.id.clone(), d.clone())))
        .collect();
    let mut observations = visual::records(store)?;
    let original_observations = observations.len();
    let context_observations = discovery::records(store)?;
    let new_observations = context_observations.len();
    observations.extend(context_observations);
    // Presence is structural evidence. Withholding publication prose must not
    // turn a depicted or uncertain face into an attendee (or erase a real one).
    let checked_scenes: BTreeMap<_, _> = observations
        .iter()
        .filter_map(|(id, body)| {
            serde_json::from_value::<Grounded>(body.clone())
                .ok()
                .map(|g| (id.clone(), g.observation))
        })
        .collect();
    crate::publication::apply(&mut observations);
    let ocr: BTreeMap<_, _> = crate::verification::records(store)?
        .into_iter()
        .filter(|(k, _)| active.contains(k))
        .collect();
    let facts = document_facts(store, &ocr)?;
    let review_rows = reviews(store)?;
    let effective = active_reviews(&review_rows);
    let mut people = scouting::people(store)?;
    for p in &mut people {
        p.faces.retain(|f| active.contains(&f.asset));
    }
    people.retain(|p| !p.faces.is_empty());
    let mut entities: Vec<_> = people
        .iter()
        .map(|p| {
            let faces: BTreeSet<_> = p.faces.iter().map(|f| f.id.clone()).collect();
            Entity {
                id: p.id.clone(),
                kind: "person".into(),
                label: p.label.clone().unwrap_or_else(|| {
                    format!("Unnamed group {}", &p.id[p.id.len().saturating_sub(6)..])
                }),
                owner: p.owner,
                signature: id("identity", faces),
            }
        })
        .collect();
    let mut claims = Vec::new();
    let mut suppressed = BTreeSet::new();
    let mut grouped = BTreeMap::<String, Vec<&Fact>>::new();
    for fact in &facts {
        grouped
            .entry(id("document-subject", (&fact.source, &fact.subject)))
            .or_default()
            .push(fact);
    }
    for (subject, fields) in grouped {
        // No cross-document name matching. Even identical printed names are
        // separate until the participant explicitly links their subject.
        let binding = effective
            .iter()
            .rev()
            .find(|r| r["action"] == "link_subject" && r["subject"] == subject);
        let person = binding.and_then(|r| {
            entities.iter().find(|e| {
                e.kind == "person"
                    && ((r["person"] == e.id && r["person_signature"] == e.signature)
                        || r["faces"].as_array().is_some_and(|faces| {
                            !faces.is_empty()
                                && people.iter().find(|p| p.id == e.id).is_some_and(|p| {
                                    faces.iter().all(|f| p.faces.iter().any(|pf| *f == pf.id))
                                })
                        }))
            })
        });
        let all_bound_faces_absent = binding.is_some_and(|r| {
            r["faces"].as_array().is_none_or(|faces| {
                faces
                    .iter()
                    .all(|f| people.iter().all(|p| p.faces.iter().all(|pf| *f != pf.id)))
            })
        });
        if binding.is_some() && person.is_none() && all_bound_faces_absent {
            suppressed.insert(subject);
            continue;
        }
        let declared = &fields[0].subject;
        let label = if let Some(p) = person {
            format!("Document linked to {}", p.label)
        } else if declared.is_empty() {
            "Unassigned document subject".into()
        } else {
            format!("Document names {declared}")
        };
        let entity = Entity {
            id: subject.clone(),
            kind: "document_subject".into(),
            label,
            owner: false,
            signature: id("document", fields.iter().map(|f| &f.id).collect::<Vec<_>>()),
        };
        for fact in fields {
            let mut subjects = vec![subject.clone()];
            if let Some(p) = person {
                subjects.push(p.id.clone());
            }
            let domain = match fact.kind.as_str() {
                "diagnosis" | "health_result" | "prescription" => "health",
                "birth_date" if reviewed => "important_dates",
                "event" | "birth_date" => "life_events",
                "address" => "places",
                "relationship" if !reviewed => "relationships",
                "employment" | "education" => "work_education",
                _ => "documents",
            };
            let sensitive = matches!(
                fact.kind.as_str(),
                "identification"
                    | "birth_date"
                    | "diagnosis"
                    | "health_result"
                    | "prescription"
                    | "address"
            );
            let mut c = new_claim(
                domain,
                subjects,
                format!("{} · {}", fact.kind.replace('_', " "), entity.label),
                format!("{}: {}", fact.label, fact.value),
                "source-stated",
                vec![fact.source.clone()],
                &dates,
            );
            c.sensitive = sensitive;
            c.predicate = fact.kind.clone();
            c.fact_ids = vec![fact.id.clone()];
            c.attribution = if person.is_some() {
                "participant-linked document subject"
            } else {
                "document subject unresolved; not assigned to the library owner"
            }
            .into();
            c.transcription = if fact.confidence.is_some_and(|v| v >= 0.8) {
                "OCR transcription; not image-verified"
            } else {
                "uncertain OCR; verify the original before using this value"
            }
            .into();
            if !fact.confidence.is_some_and(|v| v >= 0.8) {
                c.status = "unresolved".into();
            }
            c.period = if fact.document_date.is_empty() {
                format!("{}; document's effective date unresolved", c.period)
            } else {
                format!(
                    "Document states {}; capture date is separate",
                    fact.document_date
                )
            };
            c.alternatives=vec!["A saved or forwarded document can concern someone else; its presence does not establish current circumstances.".into()];
            if domain == "work_education"
                && person.is_some()
                && let Some(stated_day) = date(&fact.document_date)
            {
                c.context = json!({"effective_day":stated_day.to_string()});
            }
            if let Some(relation) = &fact.relationship {
                let suggestions = |name: &str| {
                    entities
                        .iter()
                        .filter(|e| {
                            e.kind == "person" && e.label.trim().eq_ignore_ascii_case(name.trim())
                        })
                        .map(|e| e.id.clone())
                        .collect::<Vec<_>>()
                };
                c.context = json!({"kind":"document_relationship","statement":relation,"subject_candidates":suggestions(&relation.subject),"object_candidates":suggestions(&relation.object),"identity_status":"unassigned; exact-name candidates require participant confirmation"});
            }
            if domain == "health" {
                c.alternatives.push("A reported result or prescription does not by itself establish a diagnosis, current condition, or medication use.".into());
            }
            claims.push(c);
        }
        entities.push(entity);
    }
    // Keep face identities intact for document links and explicit participant corrections.
    // Only the copy used for inferred attendance omits faces depicted on other media.
    let mut attendees = people.clone();
    for p in &mut attendees {
        p.faces.retain(|f| {
            checked_scenes
                .get(&f.asset)
                .is_none_or(|o| o.supports_presence(&f.id))
        });
    }
    // Derive candidate pairs from shared sources. Reviewed pilots use named people.
    let named: Vec<_> = attendees
        .iter()
        .filter(|p| !reviewed || p.label.is_some())
        .collect();
    let pairs: Vec<_> = {
        let mut by_source: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        for (i, p) in named.iter().enumerate() {
            for face in &p.faces {
                by_source.entry(&face.asset).or_default().insert(i);
            }
        }
        let mut pairs = BTreeSet::new();
        for ids in by_source.values() {
            let ids: Vec<_> = ids.iter().copied().collect();
            for (i, a) in ids.iter().enumerate() {
                for b in &ids[i + 1..] {
                    pairs.insert((*a, *b));
                }
            }
        }
        pairs.into_iter().collect()
    };
    for (i, j) in pairs {
        let a = named[i];
        let left: BTreeSet<_> = a.faces.iter().map(|f| f.asset.clone()).collect();
        let b = named[j];
        let right: BTreeSet<_> = b.faces.iter().map(|f| f.asset.clone()).collect();
        let shared: Vec<_> = left.intersection(&right).cloned().collect();
        if shared.is_empty() {
            continue;
        }
        let days: BTreeSet<_> = shared.iter().filter_map(|s| dates.get(s)).collect();
        let support = evidence::support(store, &shared, "capture")?;
        let count = support["source_groups_after_known_copy_links"]
            .as_u64()
            .unwrap_or(0);
        let repeated = days.len() >= 3 && count >= 3;
        let label = |pid: &str| entities.iter().find(|e| e.id == pid).unwrap().label.clone();
        let mut c = new_claim(
            "relationships",
            vec![a.id.clone(), b.id.clone()],
            format!("{} & {}", label(&a.id), label(&b.id)),
            format!(
                "{} shared images across {} dated days and {count} groups after known copy links. {}",
                shared.len(),
                days.len(),
                if repeated {
                    "A recurring social connection is a candidate for review."
                } else {
                    "There is not enough repeated evidence to characterize the connection."
                }
            ),
            if repeated {
                "proposed interpretation"
            } else {
                "observed pattern"
            },
            shared,
            &dates,
        );
        c.attribution = "reviewed face groups; individual face matches remain fallible".into();
        c.predicate = if repeated {
            "recurring_social_connection"
        } else {
            "shared_images"
        }
        .into();
        c.alternatives=vec!["Friends, relatives, colleagues, event guests, or people shown in saved images can produce this pattern. Relationship type is unresolved.".into()];
        c.support = support;
        c.support["distinct_capture_days"] = json!(days.len());
        claims.push(c);
    }
    let joint_context = context::add(
        store,
        &inv,
        &observations,
        &attendees,
        &relationships::context_anchors(store, &people)?,
        &mut entities,
        &mut claims,
    )?;
    add_activities(&observations, &attendees, &dates, &mut claims);
    if reviewed {
        occasions::add(
            &inv,
            &observations,
            &ocr,
            &facts,
            &attendees,
            &dates,
            &mut claims,
        );
    }
    relationships::add(store, &people, &entities, &mut claims)?;
    if reviewed {
        let named_ids: BTreeSet<_> = people
            .iter()
            .filter(|p| p.label.is_some())
            .map(|p| &p.id)
            .collect();
        claims.retain(|c| {
            c.domain != "relationships"
                || (c.subjects.len() == 2 && c.subjects.iter().all(|id| named_ids.contains(id)))
        });
    }
    // Changed addresses/employment/values are alternatives across documents,
    // not automatic contradictions; compare only participant-linked subjects.
    for c in &mut claims {
        if c.support.is_null() {
            c.support = evidence::support(
                store,
                &c.source_ids,
                if c.fact_ids.is_empty() {
                    "capture"
                } else {
                    "document"
                },
            )?;
        }
        if !c.context.is_null() {
            c.support["distinct_capture_days"] = json!(
                c.source_ids
                    .iter()
                    .filter_map(|s| dates.get(s))
                    .collect::<BTreeSet<_>>()
                    .len()
            );
        }
        c.id = id(
            "claim",
            (
                &c.domain,
                &c.predicate,
                &c.subjects,
                &c.source_ids,
                &c.fact_ids,
            ),
        );
        let signatures: Vec<_> = c
            .subjects
            .iter()
            .filter_map(|s| {
                entities
                    .iter()
                    .find(|e| &e.id == s)
                    .map(|e| (&e.id, &e.signature))
            })
            .collect();
        c.basis = id(
            "basis",
            (&c.detail, &c.period, &c.support, &c.attribution, signatures),
        );
        if !c.context.is_null() {
            c.basis = id("context-basis", (&c.basis, &c.context));
        }
    }
    if reviewed {
        let named = attendees
            .iter()
            .filter(|p| p.label.is_some())
            .cloned()
            .collect::<Vec<_>>();
        guesses::apply(&inv, &observations, &named, &mut claims);
    } else {
        guesses::apply(&inv, &observations, &attendees, &mut claims);
    }
    for c in &mut claims {
        if c.best_guess.is_some() {
            c.basis = id("guess-review", (&c.basis, &c.best_guess));
        }
        apply_claim_review(c, &effective);
    }
    let mut overlaps = BTreeMap::<(String, String), Vec<usize>>::new();
    for (i, c) in claims
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.fact_ids.is_empty())
    {
        for s in &c.subjects {
            if entities.iter().any(|e| e.kind == "person" && e.id == *s) {
                overlaps
                    .entry((s.clone(), c.domain.clone()))
                    .or_default()
                    .push(i);
            }
        }
    }
    for indices in overlaps.values().filter(|is| is.len() > 1) {
        for i in indices {
            claims[*i].alternatives.push("Other records are linked to this person. Different dates or values may represent change; no current value is selected automatically.".into());
        }
    }
    let owner_ids: BTreeSet<_> = entities
        .iter()
        .filter(|e| e.owner)
        .map(|e| e.id.as_str())
        .collect();
    let domains = [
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
    ];
    claims.sort_by(|a, b| {
        let rank = |c: &Claim| {
            (
                domains.iter().position(|d| *d == c.domain).unwrap_or(99),
                !c.subjects.iter().any(|s| owner_ids.contains(s.as_str())),
                c.status == "contradicted",
                c.status != "participant-confirmed",
                c.best_guess.is_none(),
                std::cmp::Reverse(c.support["distinct_capture_days"].as_u64().unwrap_or(0)),
            )
        };
        rank(a)
            .cmp(&rank(b))
            .then(a.title.cmp(&b.title))
            .then(a.id.cmp(&b.id))
    });
    let extraction = extraction::status(store)?;
    let gaps=vec!["This is a sparse sample: absence of a person, activity or event is not evidence it did not occur.".into(),"Home, work and education labels are historical best guesses from recurrence and scene context. GPS describes capture areas, not exact venues or confirmed residence.".into(),"Document dates, patients and holders are kept separate from capture dates and face identities. No diagnosis is inferred from a lab value, medicine or appearance.".into(),"Relationship cards can propose low-confidence roles from repeated shared settings, travel and attributed text. A possible partner is a hypothesis, not an established relationship; relatives or friends can produce the same pattern. Appearance alone does not establish kinship, romance, personality or political/religious identity.".into()];
    let ocr_failures: i64 = store.db.query_row(
        "SELECT count(*) FROM observations WHERE stage='ocr' AND status='failed'",
        [],
        |r| r.get(0),
    )?;
    let crop_failures: i64 = store.db.query_row(
        "SELECT count(*) FROM observations WHERE stage='ocr-verify' AND status='failed'",
        [],
        |r| r.get(0),
    )?;
    let mut coverage = json!({"image_observations":original_observations,"context_image_observations":new_observations,"joint_context":joint_context,"context_discovery":discovery::status(store)?,"saved_ocr_sources":ocr.len(),"native_ocr_failed_requests":ocr_failures,"crop_verification_failed_requests":crop_failures,"document_facts":facts.len(),"visible_person_groups":people.len(),"named_people":people.iter().filter(|p| p.label.is_some() || p.owner).count(),"metadata_assets":active.len(),"document_extraction":extraction,"suppressed_document_subjects":suppressed.len(),"new_images_analyzed":new_observations});
    let offline_ocr:i64=store.db.query_row("SELECT count(*) FROM observations WHERE stage='ocr' AND status='done' AND json_extract(body,'$.ocr_method')='tesseract-5.5.1-hin-eng'",[],|r|r.get(0))?;
    if offline_ocr > 0 {
        coverage["offline_ocr_sources"] = json!(offline_ocr);
    }
    if reviewed && let Some(plan) = crate::workflow::pipeline::saved(store)? {
        if let Some(preview) = plan.outcomes.get("preview") {
            coverage["image_preview"] = preview.clone();
        }
        coverage["unreadable_archives"] = plan
            .outcomes
            .get("import")
            .and_then(|v| v["unreadable_archives"].as_u64())
            .map_or(json!(0), |n| json!(n));
        if let Some(gaps) = plan
            .outcomes
            .get("automatic_gaps")
            .and_then(Value::as_object)
        {
            coverage["unavailable_phases"] = json!(
                gaps.keys()
                    .map(|stage| stage.replace('_', " "))
                    .collect::<Vec<_>>()
            );
        }
        coverage["used_embedded_metadata_fallback"] =
            json!(store.get("native_metadata_fallback")?.is_some());
    }
    if crate::execution::enabled(store)? {
        let audit = crate::workflow::coverage::native(store)?;
        coverage["native_face_failed_requests"] = audit["stages"]["faces"]["failed"].clone();
        coverage["native_ocr_failed_requests"] = audit["stages"]["ocr"]["failed"].clone();
        coverage["crop_verification_failed_requests"] =
            audit["stages"]["ocr-verify"]["failed"].clone();
        coverage["native_ocr_rejected_regions"] = audit["rejected_ocr_regions"].clone();
        coverage["native_work"] = audit;
        let inv = store.inventory()?;
        coverage["input_files"] = json!({"supported_unique_photos":inv.coverage.unique_stills,"sampling_denominator":"supported unique photos","skipped_videos":inv.coverage.skipped_videos,"skipped_unsupported_entries":inv.coverage.skipped_unsupported_entries,"skipped_unsupported_bytes":inv.coverage.skipped_unsupported_bytes,"skipped_unsupported_types":inv.coverage.skipped_unsupported_types,"fine_location_ambiguous_sources":inv.assets.iter().filter(|a|a.gps.is_some()&&!a.gps_conflict&&!crate::metadata::fine_gps_usable(a)).count()});
    }
    if reviewed {
        let groups = evidence::capture_copies(store, &inv)?;
        let mut counts = store.db.prepare(
            "SELECT asset, json_array_length(body,'$.faces') FROM observations
             WHERE stage='faces' AND status='done' AND json_type(body,'$.faces')='array'",
        )?;
        // Include detections from ignored and unnamed groups in the scene count.
        let detected_faces = counts
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)? as usize))
            })?
            .collect::<std::result::Result<BTreeMap<_, _>, _>>()?;
        let (map_names, map_source) =
            crate::localities::SiteNames::read(&store.root.join("place-names.geojson"));
        coverage["place_name_source"] = json!(map_source);
        let mut comparisons = questions::build(
            &inv,
            &people,
            &observations,
            &checked_scenes,
            &ocr,
            &claims,
            &groups,
            &detected_faces,
            &map_names,
        );
        for c in &mut comparisons {
            apply_claim_review(c, &effective);
        }
        claims.extend(comparisons);
    }
    let revision = id(
        "profile",
        (
            VERSION,
            profile::revision(store)?,
            &observations,
            &facts,
            &review_rows,
            &claims,
            &coverage,
        ),
    );
    let facts = facts
        .into_iter()
        .filter(|f| !suppressed.contains(&id("document-subject", (&f.source, &f.subject))))
        .collect();
    let mut attendance = BTreeMap::<String, BTreeSet<String>>::new();
    for person in attendees.iter().filter(|p| p.label.is_some()) {
        for face in person
            .faces
            .iter()
            .filter(|f| checked_scenes.contains_key(&f.asset))
        {
            attendance
                .entry(face.asset.clone())
                .or_default()
                .insert(person.id.clone());
        }
    }
    let scope = synthesis_audit::Scope {
        active,
        dates,
        attendance,
    };
    Ok((
        Profile {
            version: VERSION.into(),
            revision,
            coverage,
            entities,
            claims,
            facts,
            gaps,
        },
        scope,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        grounding,
        model::{Asset, Coverage, FORMAT, Inventory, Metadata},
    };

    #[test]
    fn publication_preserves_presence_for_relationships_comparisons_and_audit() {
        for (description, linked, present) in [
            ("A face shown on the screen", true, false),
            ("A screen shows a person", false, false),
            ("Standing beside the television", true, true),
        ] {
            for temporal in [false, true] {
                let temporary = tempfile::tempdir().unwrap();
                let store = Store::open(temporary.path()).unwrap();
                let assets = ["2020-01-01", "2021-02-03", "2022-03-05"]
                    .map(|day| Asset {
                        id: digest(day.as_bytes()),
                        kind: "still".into(),
                        copies: vec![],
                        metadata: Metadata::default(),
                        capture_day: Some(day.into()),
                        capture_utc: None,
                        date_conflict: false,
                        gps: None,
                        gps_conflict: false,
                        origin: "possible_camera".into(),
                    })
                    .to_vec();
                let inventory = Inventory {
                    format: FORMAT.into(),
                    run_id: store.run_id.clone(),
                    snapshot: "fixture".into(),
                    complete: true,
                    coverage: Coverage::default(),
                    assets,
                    issues: vec![],
                };
                store.write(|tx| {
                    tx.execute("INSERT INTO snapshots VALUES('fixture', ?)",
                        [serde_json::to_string(&inventory)?])?;
                    tx.set("inventory", "fixture")?;
                    tx.set("reviewed_pilot", crate::workflow::pipeline::REVIEWED_VERSION)?;
                    for asset in &inventory.assets {
                        let faces = json!({"faces":[
                            {"box":[0.1,0.1,0.2,0.2],"detection_confidence":1.0,"embedding":[1.0,0.0],"thumbnail":""},
                            {"box":[0.6,0.1,0.2,0.2],"detection_confidence":1.0,"embedding":[0.0,1.0],"thumbnail":""}
                        ]});
                        tx.execute("INSERT INTO observations VALUES(?,?,'faces','fixture','done',?,NULL,1)",
                            [&asset.id, &asset.id, &faces.to_string()])?;
                    }
                    Ok(())
                }).unwrap();
                let people = scouting::people(&store).unwrap();
                for person in &people {
                    scouting::feedback(
                        &store,
                        "name",
                        json!({
                            "person":person.id,"label":format!("Member {}",person.faces[0].index)
                        }),
                    )
                    .unwrap();
                }
                let mut saved = BTreeMap::new();
                for asset in &inventory.assets {
                    let mut faces: Vec<_> = people
                        .iter()
                        .flat_map(|p| &p.faces)
                        .filter(|f| f.asset == asset.id)
                        .cloned()
                        .collect();
                    faces.sort_by_key(|f| f.index);
                    let detail =
                        format!("{description}{}.", if temporal { " at night" } else { "" });
                    let mut raw = json!({"medium":"photograph","layout":"single_scene","visible":[
                        {"subject":"person","detail":"Standing beside the television.","face_id":"F1"},
                        {"subject":"person","detail":detail,"face_id":if linked {json!("F2")} else {Value::Null}}
                    ],"documentary":[],"uncertainties":[]});
                    if present {
                        raw["visible"].as_array_mut().unwrap().push(json!({
                            "subject":"screen","detail":"The screen shows a person.","face_id":null
                        }));
                    }
                    let grounded =
                        grounding::validate(&raw, &grounding::context(&faces, &json!({"ocr":[]})))
                            .unwrap();
                    assert!(grounded.observation.supports_presence(&faces[0].id));
                    assert_eq!(
                        grounded.observation.supports_presence(&faces[1].id),
                        present
                    );
                    let body = serde_json::to_string(&grounded).unwrap();
                    store.write(|tx| {
                        tx.execute("INSERT INTO visual_jobs(id,asset,phase,version,status,attempts,context,body) VALUES(?,?,'observe','fixture','done',1,'{}',?)",
                            [&asset.id, &asset.id, &body])?;
                        Ok(())
                    }).unwrap();
                    saved.insert(asset.id.clone(), serde_json::to_value(grounded).unwrap());
                }

                let (_, scope) = assemble_evidence(&store).unwrap();
                for person in &people {
                    for face in &person.faces {
                        assert_eq!(
                            scope.attendance[&face.asset].contains(&person.id),
                            face.index == 0 || present,
                            "{description}; temporal={temporal}"
                        );
                    }
                }
                let profile = super::super::build(&store).unwrap();
                for predicate in ["recurring_social_connection", questions::KIND] {
                    assert_eq!(
                        profile
                            .claims
                            .iter()
                            .any(|c| c.domain == "relationships" && c.predicate == predicate),
                        present,
                        "{predicate}: {description}; temporal={temporal}"
                    );
                }
                assert!(
                    !serde_json::to_string(&profile)
                        .unwrap()
                        .contains("at night")
                );
                assert_eq!(
                    visual::records(&store).unwrap(),
                    saved,
                    "Publication must leave the original observations intact"
                );
            }
        }
    }
}
