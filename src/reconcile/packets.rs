use super::*;

pub fn packet_source(grounded: &Grounded, native_ocr: &Value) -> Value {
    let low_regions: BTreeSet<_> = native_ocr["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, r)| r["confidence"].as_f64().is_some_and(|c| c < 0.8))
        .map(|(i, _)| format!("T{}", i + 1))
        .collect();
    let mut observation = grounded.observation.clone();
    // Document scene prose can contain uncited transcriptions. Keep it in the
    // source record, but give reconciliation only checked documentary channels.
    let withheld_visual =
        if observation.medium == "document" || observation.layout == "text_dominant" {
            let count = observation.visible.len();
            observation.visible.clear();
            count
        } else {
            0
        };
    let mut statuses = Vec::new();
    let mut withheld = Vec::new();
    let mut withheld_values = Vec::new();
    let mut index = 0;
    observation.documentary.retain(|field| {
        let status = grounded.transcription_status.get(index).map(String::as_str).unwrap_or("unverified");
        index += 1;
        if status == "low_confidence_ocr_unverified" || field.ocr_ids.iter().any(|id|low_regions.contains(id)) {
            withheld_values.push(field.value.clone());
            withheld.push(json!({"ocr_ids":field.ocr_ids,"role":field.role,"reason":"low-confidence transcription; original text retained in source report"}));
            false
        } else {
            statuses.push(status.to_string());
            true
        }
    });
    for uncertainty in &mut observation.uncertainties {
        for value in &withheld_values {
            if !value.is_empty() {
                *uncertainty = uncertainty.replace(value, "[unresolved transcription]");
            }
        }
    }
    let mut original_text = crate::grounding::context(&[], native_ocr);
    for row in original_text["ocr"].as_array_mut().into_iter().flatten() {
        if row["confidence"].as_f64().is_some_and(|c| c < 0.8) {
            row["text"] = json!("[uncertain OCR withheld pending image review]");
        }
    }
    let native_fields =
        crate::grounding::literal_fields(&crate::grounding::context(&[], native_ocr))
            .into_iter()
            .filter(|f| {
                f.status != "low_confidence_ocr_unverified"
                    && !observation
                        .documentary
                        .iter()
                        .any(|d| d.value == f.value && d.ocr_ids.contains(&f.ocr_id))
            })
            .collect::<Vec<_>>();
    json!({"observation":observation,"transcription_status":statuses,"withheld_fields":withheld,"document_scene_descriptions_withheld":withheld_visual,"warnings":grounded.warnings,"native_ocr":original_text["ocr"],"native_fields":native_fields,"native_field_method":"literal printed label/value split; unverified OCR, no owner or person link inferred","ocr_regions_omitted":original_text["ocr_regions_omitted"]})
}

/// Partition arrays rather than cutting facts or dropping a source. Original
/// sources stay immutable; each generated packet records its partition scope.
fn source_parts(source: &Value) -> Vec<Value> {
    let paths = [
        "/native_ocr",
        "/native_fields",
        "/observation/visible",
        "/observation/documentary",
        "/withheld_fields",
    ];
    let mut base = source.clone();
    let mut items = vec![];
    for path in paths {
        if let Some(rows) = base.pointer_mut(path)
            && let Some(rows_array) = rows.as_array()
        {
            for row in rows_array {
                if path == "/native_ocr" && row["text"].as_str().is_some_and(|t| t.len() > 2000) {
                    let text = row["text"].as_str().unwrap();
                    let mut parts = vec![];
                    let mut part = String::new();
                    for c in text.chars() {
                        if part.len() + c.len_utf8() > 2000 {
                            parts.push(std::mem::take(&mut part));
                        }
                        part.push(c);
                    }
                    if !part.is_empty() {
                        parts.push(part);
                    }
                    let count = parts.len();
                    for (i, text) in parts.into_iter().enumerate() {
                        let mut item = row.clone();
                        item["text"] = json!(text);
                        item["text_partition"] = json!({"part":i+1,"total":count});
                        items.push((path, item));
                    }
                } else {
                    items.push((path, row.clone()));
                }
            }
            *rows = json!([]);
        }
    }
    let mut current = base.clone();
    let mut out = vec![];
    let mut count = 0;
    for (path, item) in items {
        if count > 0 && current.to_string().len() + item.to_string().len() > 7000 {
            out.push(current);
            current = base.clone();
            count = 0;
        }
        current
            .pointer_mut(path)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(item);
        count += 1;
    }
    if count > 0 || out.is_empty() {
        out.push(current);
    }
    let n = out.len();
    for (i, p) in out.iter_mut().enumerate() {
        p["evidence_partition"] = json!({"part":i+1,"total":n,"scope":"partial source context; do not infer absent subject labels"});
    }
    out
}

pub fn input_revision(store: &Store) -> Result<String> {
    let _snapshot = store.snapshot()?;
    let active: BTreeSet<_> = evidence::active_inventory(store)?
        .assets
        .into_iter()
        .map(|a| a.id)
        .collect();
    let native_ocr: BTreeMap<_, _> = crate::verification::records(store)?
        .into_iter()
        .filter(|(id, _)| active.contains(id))
        .collect();
    let mut people = scouting::people(store)?;
    people.sort_by(|a, b| a.id.cmp(&b.id));
    let identity: Vec<_> = people
        .iter()
        .map(|p| {
            let mut faces: Vec<_> = p.faces.iter().map(|f| &f.id).collect();
            faces.sort();
            let mut row = json!({"id":p.id,"faces":faces,"owner":p.owner});
            if !p.different_from.is_empty() {
                row["participant_different_from"] = json!(p.different_from);
            }
            row
        })
        .collect();
    let mut inputs = json!({"inventory":store.get("inventory")?,"visual":visual::records(store)?,"native_ocr":native_ocr,"identities":identity,"source_policy":evidence::revision(store)?});
    if crate::execution::enabled(store)? {
        inputs["context_observations"] = json!(crate::connected::discovery::records(store)?);
    }
    if crate::workflow::pipeline::reviewed(store)? {
        inputs["names"] = json!(people.iter().map(|p| (&p.id, &p.label)).collect::<Vec<_>>());
        inputs["extracted_documents"] =
            json!(crate::connected::extraction::records(store, &native_ocr)?);
        inputs["connected_reviews"] = json!(store.get("connected_reviews")?);
    }
    if let Some(id) = store.get("visual_sample")?
        && crate::expansion::load(store, &id)?.parent.is_some()
    {
        inputs["sample_expansion"] = json!(id);
    }
    Ok(digest(&serde_json::to_vec(&inputs)?))
}
fn complete_source(source: &mut Value, ocr: &Value) {
    let rows: Vec<_> = ocr["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, row)| {
            let mut r =
                json!({"id":format!("T{}",i+1),"text":row["text"],"confidence":row["confidence"]});
            if row["verification"]["status"] == "crop_agreement_unverified" {
                r["recognition"] = json!("crop_agreement_unverified");
            }
            r
        })
        .collect();
    let fields = crate::grounding::literal_fields(&json!({"ocr":rows}))
        .into_iter()
        .filter(|f| f.status != "low_confidence_ocr_unverified" && f.quote.len() <= 3000)
        .collect::<Vec<_>>();
    source["native_ocr"] = json!(
        rows.into_iter()
            .map(|mut r| {
                if r["confidence"].as_f64().is_some_and(|c| c < 0.8) {
                    r["text"] = json!("[uncertain OCR withheld pending image review]");
                }
                r
            })
            .collect::<Vec<_>>()
    );
    source["native_fields"] = json!(fields);
    source["ocr_regions_omitted"] = json!(0);
}

/// One packet per source is a conservative initial assumption for short evidence.
/// Long sources use the executor's exact partitioner; later frozen plans are exact.
pub fn forecast_packets(store: &Store, selected: usize) -> Result<usize> {
    if crate::workflow::pipeline::reviewed(store)? {
        return Ok(focused_limit(selected));
    }
    let observed = visual::records(store)?;
    let ocr = crate::verification::records(store)?;
    let excluded = evidence::excluded(store)?;
    let sample = store
        .get("visual_sample")?
        .map(|id| {
            store
                .db
                .query_row("SELECT body FROM samples WHERE id=?", [id], |r| {
                    r.get::<_, String>(0)
                })
        })
        .transpose()?;
    let sample: Value = sample
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or(json!({}));
    let mut count = 0;
    for id in sample["selected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["asset"].as_str())
        .filter(|s| !excluded.contains(*s))
    {
        let native = ocr.get(id).cloned().unwrap_or(json!({"ocr":[]}));
        let mut source = if let Some(body) = observed.get(id) {
            packet_source(&serde_json::from_value(body.clone())?, &native)
        } else {
            json!({"observation":{"visible":[],"documentary":[]},"unobserved_visual_allowance":" ".repeat(1200)})
        };
        complete_source(&mut source, &native);
        count += if source.to_string().len() > 8000 {
            source_parts(&source).len()
        } else {
            1
        };
    }
    Ok(if sample["selected"].is_array() {
        count
    } else {
        selected
    })
}

pub(super) fn focused_limit(selected: usize) -> usize {
    selected
        .div_ceil(3)
        .min(crate::connected::questions::SECTIONS.len() * 2 + 2)
}

fn focused_packets(store: &Store) -> Result<Vec<Packet>> {
    let profile = crate::connected::build_evidence(store)?;
    focused_packets_for_profile(store, &profile, None)
}

/// Use the same verified, place-scoped people evidence as the profile. The
/// origin/bookend photos and inferred same-day associations are not companions.
fn verified_presence(claim: &crate::connected::Claim) -> BTreeMap<&str, BTreeSet<&str>> {
    let destination = claim.context["destination_source_ids"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .collect::<BTreeSet<_>>()
        });
    claim.context["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let person = row["person"].as_str()?;
            let sources: BTreeSet<_> = row["verified_source_ids"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|source| destination.as_ref().is_none_or(|ids| ids.contains(source)))
                .collect();
            (!sources.is_empty()).then_some((person, sources))
        })
        .collect()
}

pub(super) fn focused_packets_for_profile(
    store: &Store,
    profile: &crate::connected::Profile,
    retained_claims: Option<&BTreeSet<&str>>,
) -> Result<Vec<Packet>> {
    let inv = evidence::active_inventory(store)?;
    let by_id: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut observations = visual::records(store)?;
    observations.extend(crate::connected::discovery::records(store)?);
    let mut comparisons = crate::connected::questions::packets(&profile.claims, &observations)?;
    comparisons.retain(|p| {
        retained_claims.is_none_or(|ids| ids.contains(p.body["claim_id"].as_str().unwrap()))
    });
    let selected = store
        .get("visual_sample")?
        .map(|id| crate::expansion::load(store, &id).map(|sample| sample.target))
        .transpose()?
        .unwrap_or(0);
    let people = scouting::people(store)?;
    let named: BTreeMap<_, _> = people
        .iter()
        .filter(|p| p.label.is_some())
        .map(|p| (p.id.as_str(), p))
        .collect();
    let sensitive_sources: BTreeSet<_> = profile
        .claims
        .iter()
        .filter(|c| c.sensitive)
        .flat_map(|c| c.source_ids.iter().map(String::as_str))
        .collect();
    let mut queues = BTreeMap::<&str, std::collections::VecDeque<Packet>>::new();
    for claim in &profile.claims {
        if retained_claims.is_some_and(|ids| !ids.contains(claim.id.as_str())) {
            continue;
        }
        let domain = claim.domain.as_str();
        if claim.predicate == crate::connected::questions::KIND
            || (!comparisons.is_empty() && claim.context["kind"] != "visit")
        {
            continue;
        }
        if claim.sensitive
            || claim.review.is_some()
            || claim.context["kind"] == "region"
            || !matches!(
                domain,
                "relationships"
                    | "places"
                    | "venues"
                    | "visits"
                    | "activities"
                    | "life_events"
                    | "important_dates"
                    | "work_education"
            )
            || (domain == "relationships"
                && (claim.subjects.len() != 2
                    || claim
                        .subjects
                        .iter()
                        .any(|p| !named.contains_key(p.as_str()))))
            || (!claim.fact_ids.is_empty() && claim.context["kind"] != "important_date")
        {
            continue;
        }
        let meaningful = claim.best_guess.is_some()
            || claim.context["kind"] == "important_date"
            || claim.support["distinct_capture_days"]
                .as_u64()
                .is_some_and(|n| n >= 2);
        if !meaningful {
            continue;
        }
        let place_scope = claim.context["kind"]
            .as_str()
            .is_some_and(|kind| matches!(kind, "base" | "venue" | "visit"));
        let presence = verified_presence(claim);
        let mut scoped_people: Vec<_> = claim
            .subjects
            .iter()
            .filter_map(|id| named.get(id.as_str()))
            .copied()
            .collect();
        if place_scope {
            let mut present: Vec<_> = presence
                .iter()
                .filter_map(|(&id, sources)| {
                    let person = named.get(id)?;
                    Some((*person, sources.len()))
                })
                .collect();
            present.sort_by(|(a, n), (b, m)| {
                b.owner.cmp(&a.owner).then(m.cmp(n)).then(a.id.cmp(&b.id))
            });
            scoped_people = present
                .into_iter()
                .map(|(person, _)| person)
                .take(4)
                .collect();
        }
        let mut face_labels = BTreeMap::new();
        for (i, person) in scoped_people.iter().enumerate() {
            for face in &person.faces {
                if !place_scope || presence[person.id.as_str()].contains(face.asset.as_str()) {
                    face_labels.insert(face.id.as_str(), format!("Person {}", i + 1));
                }
            }
        }
        let mut options: Vec<_> = claim
            .source_ids
            .iter()
            .filter(|s| by_id.contains_key(s.as_str()) && !sensitive_sources.contains(s.as_str()))
            .collect();
        let supporting = claim
            .best_guess
            .as_ref()
            .map(|g| g.supporting_source_ids.iter().collect::<BTreeSet<_>>())
            .unwrap_or_default();
        options.sort_by_key(|s| {
            (
                place_scope
                    && !scoped_people
                        .iter()
                        .any(|p| presence[p.id.as_str()].contains(s.as_str())),
                !supporting.contains(s),
                !observations.contains_key(s.as_str()),
                by_id[s.as_str()].capture_day.as_deref(),
                s.as_str(),
            )
        });
        let mut seen_days = BTreeSet::new();
        let mut sources = Vec::new();
        let mut assets = Vec::new();
        for source in options {
            let day = by_id[source.as_str()]
                .capture_day
                .as_deref()
                .filter(|_| !by_id[source.as_str()].date_conflict);
            if let Some(day) = day
                && !seen_days.insert(day)
            {
                continue;
            }
            let g = observations
                .get(source.as_str())
                .and_then(|v| serde_json::from_value::<Grounded>(v.clone()).ok())
                .filter(|g| {
                    g.observation.medium == "photograph" && g.observation.layout == "single_scene"
                });
            let people: Vec<_> = g.as_ref().and_then(|g|g.observation.person_observations.as_ref())
                .into_iter().flatten().filter_map(|r| {
                    let subject=face_labels.get(r.face_id.as_str())?;
                    let with=r.with_face_id.as_deref().and_then(|f|face_labels.get(f));
                    Some(json!({"person":subject,"action":r.action,"clothing":r.clothing,"expression":r.expression,"interaction":r.interaction,"with":with}))
                }).collect();
            let settings = g.as_ref().map(crate::context_observation::signals);
            let represented: BTreeSet<_> = scoped_people
                .iter()
                .flat_map(|p| &p.faces)
                .filter(|f| f.asset == *source)
                .filter_map(|f| face_labels.get(f.id.as_str()))
                .collect();
            let (visible_people, tentative_links) = if g.is_some() {
                (represented, BTreeSet::new())
            } else {
                (BTreeSet::new(), represented)
            };
            sources.push(json!({"source_id":format!("S{}",assets.len()+1),"capture_day":day,"settings":settings,
                "photographed_people":visible_people,"tentative_face_links_only":tentative_links,"person_observations":people,
                "stated_date":claim.context["stated_date"],"stated_month_day":claim.context["stated_month_day"],
                "occasion":claim.context["occasion"]}));
            assets.push(source.clone());
            if assets.len() >= 6 {
                break;
            }
        }
        if assets.is_empty() {
            continue;
        }
        let focus = if claim.context["kind"] == "visit" {
            "What happened during this visit, and who is pictured at the destination?"
        } else {
            match domain {
                "relationships" => "How are these two people likely connected?",
                "places" | "venues" => {
                    "What was the likely role of this place in this period, and who is pictured there?"
                }
                "visits" => {
                    "What happened during this visit, and who is pictured at the destination?"
                }
                "life_events" | "important_dates" => {
                    "What occasion or important date does the evidence support?"
                }
                _ => "What recurring activity or life context does this evidence support?",
            }
        };
        let roles: Vec<_> = claim.context["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .take(6)
            .map(|r| json!({"role":r["role"],"independent_days":r["days"],"period":r["period"]}))
            .collect();
        let body = json!({"domain":domain,"claim_id":claim.id,"focus":focus,"period":claim.period,
            "person_ids":scoped_people.iter().map(|p|&p.id).collect::<Vec<_>>(),
            "place_scope":claim.context["kind"],
            "statistics":{"dated_days":claim.support["distinct_capture_days"],"source_groups":claim.support["source_groups_after_known_copy_links"]},
            "leading_candidate":claim.best_guess.as_ref().map(|g|&g.label),
            "context_role_counts":roles,
            "sources":sources});
        queues.entry(domain).or_default().push_back(Packet {
            id: digest(json!({"assets":assets,"body":body}).to_string().as_bytes()),
            focus: focus.into(),
            assets,
            body,
        });
    }
    let limit = retained_claims.map_or_else(|| focused_limit(selected), BTreeSet::len);
    let limit = if comparisons.is_empty() {
        limit
    } else {
        limit.min(comparisons.len() + 2)
    };
    comparisons.truncate(limit);
    let mut packets = comparisons;
    while packets.len() < limit {
        let before = packets.len();
        for queue in queues.values_mut() {
            if let Some(packet) = queue.pop_front() {
                packets.push(packet);
            }
            if packets.len() == limit {
                break;
            }
        }
        if packets.len() == before {
            break;
        }
    }
    Ok(packets)
}

pub fn make_packets(store: &Store) -> Result<Vec<Packet>> {
    if crate::workflow::pipeline::reviewed(store)? {
        return focused_packets(store);
    }
    let _snapshot = store.snapshot()?;
    let inv = evidence::active_inventory(store)?;
    let mut observations = visual::records(store)?;
    if crate::execution::enabled(store)? {
        observations.extend(crate::connected::discovery::records(store)?);
    }
    crate::publication::apply(&mut observations);
    let native_ocr = crate::verification::records(store)?;
    let active: BTreeSet<_> = inv.assets.iter().map(|a| a.id.as_str()).collect();
    let people = scouting::people(store)?;
    let active_people: BTreeSet<_> = people
        .iter()
        .filter(|p| p.faces.iter().any(|f| active.contains(f.asset.as_str())))
        .map(|p| p.id.as_str())
        .collect();
    let mut links = BTreeMap::<String, Vec<Value>>::new();
    for person in &people {
        for face in &person.faces {
            let mut link = json!({"native_face_id":face.id,"person_id":person.id,"participant_owner_label":person.owner,"status":"tentative face identity link; does not establish physical co-presence"});
            let different: Vec<_> = person
                .different_from
                .iter()
                .filter(|id| active_people.contains(id.as_str()))
                .collect();
            if !different.is_empty() {
                link["participant_different_from"] = json!(different);
            }
            links.entry(face.asset.clone()).or_default().push(link);
        }
    }
    let by_id: BTreeMap<_, _> = inv.assets.iter().map(|a| (a.id.clone(), a)).collect();
    let source_cache: BTreeMap<_, _> = observations
        .iter()
        .map(|(id, body)| {
            let grounded: Grounded = serde_json::from_value(body.clone())?;
            let ocr = native_ocr
                .get(id)
                .cloned()
                .unwrap_or_else(|| json!({"ocr":[]}));
            let mut source = packet_source(&grounded, &ocr);
            if crate::execution::enabled(store)? {
                complete_source(&mut source, &ocr);
            }
            source["capture_day"] = json!(by_id[id].capture_day);
            source["date_conflict"] = json!(by_id[id].date_conflict);
            source["gps"] = json!(by_id[id].gps);
            source["tentative_face_identity_links"] =
                json!(links.get(id).cloned().unwrap_or_default());
            Ok((id.clone(), source))
        })
        .collect::<Result<_>>()?;
    let preliminary = crate::profile::preliminary(store)?;
    let groups = crate::synthesis::balanced(
        crate::synthesis::candidates(&by_id, &source_cache, &people, &preliminary),
        &by_id,
        12,
    );
    let mut packets = Vec::new();
    let mut used = BTreeSet::new();
    let mut groups: std::collections::VecDeque<_> = groups.into();
    while let Some(group) = groups.pop_front() {
        let mut assets = crate::synthesis::examples(&group, &by_id, &used, 8);
        let mut sources: Vec<Value>;
        loop {
            sources = assets
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    let mut source = source_cache[id].clone();
                    source["source_id"] = json!(format!("S{}", i + 1));
                    source
                })
                .collect();
            // Keep complete source records; reduce example count, never chop facts.
            if assets.len() <= 1
                || repair_packet(&json!({"sources":sources})).to_string().len()
                    <= if crate::execution::enabled(store)? {
                        4000
                    } else {
                        16000
                    }
            {
                break;
            }
            assets.pop();
        }
        used.extend(assets.iter().cloned());
        let source_aliases: BTreeMap<_, _> = assets
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), format!("S{}", i + 1)))
            .collect();
        let mut support = evidence::support(store, &assets, "document")?;
        fn translate(value: &mut Value, map: &BTreeMap<String, String>) {
            match value {
                Value::String(id) => {
                    if let Some(alias) = map.get(id) {
                        *id = alias.clone();
                    }
                }
                Value::Array(rows) => {
                    for row in rows {
                        translate(row, map);
                    }
                }
                Value::Object(object) => {
                    for row in object.values_mut() {
                        translate(row, map);
                    }
                }
                _ => {}
            }
        }
        translate(&mut support, &source_aliases);
        for (i, group) in support["groups"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .enumerate()
        {
            group["id"] = json!(format!("D{}", i + 1));
        }
        let focus = group.focus;
        let mut statistics = group.statistics;
        statistics["sources_in_packet"] = json!(assets.len());
        statistics["sources_omitted_from_packet"] = json!(group.assets.len() - assets.len());
        let body = repair_packet(
            &json!({"domain":group.domain,"focus":focus,"statistics":statistics,"selection_method":"balanced topic allocation; prioritize uncovered sources and distinct capture days; at most eight complete source records","documentary_support":support,"sources":sources}),
        );
        if crate::execution::enabled(store)? && body.to_string().len() > 8000 {
            // Split complete source-local fields, retaining their source identity.
            for source in body["sources"].as_array().into_iter().flatten() {
                let original = source["source_id"]
                    .as_str()
                    .and_then(|a| a.strip_prefix('S'))
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| assets.get(n.saturating_sub(1)))
                    .context("Missing source partition alias")?;
                for mut part in source_parts(source) {
                    part["source_id"] = json!("S1");
                    let part_body = repair_packet(
                        &json!({"domain":body["domain"],"focus":focus,"statistics":body["statistics"],"selection_method":"complete source-local evidence partition; no cross-part subject inference","shared_source_policies":body["shared_source_policies"],"sources":[part]}),
                    );
                    packets.push(Packet {
                        id: digest(
                            json!({"asset":original,"body":part_body})
                                .to_string()
                                .as_bytes(),
                        ),
                        focus: focus.clone(),
                        assets: vec![original.clone()],
                        body: part_body,
                    });
                }
            }
        } else {
            packets.push(Packet {
                id: digest(json!({"assets":assets,"body":body}).to_string().as_bytes()),
                focus,
                assets,
                body,
            });
        }
        if groups.is_empty() && crate::execution::enabled(store)? {
            let remaining: Vec<_> = source_cache
                .keys()
                .filter(|id| !used.contains(*id))
                .cloned()
                .collect();
            for part in remaining.chunks(8) {
                groups.push_back(crate::synthesis::Group {
                    domain: "activities".into(),
                    focus: "Remaining sampled evidence".into(),
                    assets: part.to_vec(),
                    statistics: json!({"coverage_chunk":true,"source_count":part.len()}),
                });
            }
        }
    }
    Ok(packets)
}
