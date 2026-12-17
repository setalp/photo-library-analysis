//! Source-bounded visual observations. Model output never supplies identity geometry.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "atlas-observation-12";
pub const PROMPT: &str = include_str!("../contracts/observation.prompt.txt");
pub const SCHEMA: &str = include_str!("../contracts/observation.schema.json");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visible {
    pub subject: String,
    pub detail: String,
    pub face_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Documentary {
    pub subject: String,
    pub role: String,
    pub value: String,
    pub quote: String,
    pub ocr_ids: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub medium: String,
    pub layout: String,
    pub visible: Vec<Visible>,
    pub documentary: Vec<Documentary>,
    pub uncertainties: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_context: Option<crate::context_observation::SceneContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_observations: Option<Vec<crate::workflow::PersonObservation>>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    InScene,
    Depicted,
    Uncertain,
}

impl Observation {
    pub fn presence(&self, face: &str) -> Presence {
        if self.medium != "photograph" || self.layout != "single_scene" {
            return Presence::Uncertain;
        }
        // A reference to "the photograph" can describe the camera's actual
        // scene. Require a relationship to a display or a distinct representation.
        let display_words = [
            "screen",
            "phone screen",
            "laptop screen",
            "computer screen",
            "projection screen",
            "television",
            "tv",
            "monitor",
            "display",
            "video call",
        ];
        let print_words = [
            "framed photo",
            "framed picture",
            "framed portrait",
            "printed photo",
            "poster",
            "painting",
        ];
        let related = |text: &str, relations: &[&str], objects: &[&str]| {
            let clean = text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty() && !matches!(*w, "the" | "a" | "an"))
                .collect::<Vec<_>>()
                .join(" ");
            let bounded = format!(" {clean} ");
            relations.iter().any(|rel| {
                objects
                    .iter()
                    .any(|object| bounded.contains(&format!(" {rel} {object} ")))
            })
        };
        let depicted = |t: &str| {
            related(t, &["on", "shown on", "side of"], &display_words)
                || related(t, &["in", "on", "pictured in"], &print_words)
        };
        let local = |t: &str| {
            related(
                t,
                &[
                    "beside",
                    "in front of",
                    "next to",
                    "watching",
                    "looking at",
                    "pointing at",
                ],
                &display_words,
            ) || related(
                t,
                &["holding", "pointing at"],
                &["frame", "photograph", "photo", "portrait"],
            )
        };
        let linked = self
            .visible
            .iter()
            .filter(|v| v.face_id.as_deref() == Some(face))
            .map(|v| v.detail.to_lowercase())
            .chain(
                self.person_observations
                    .iter()
                    .flatten()
                    .filter(|r| r.face_id == face)
                    .map(|r| format!("{} {}", r.action, r.interaction).to_lowercase()),
            )
            .collect::<Vec<_>>();
        let physical = linked.iter().any(|t| local(t));
        if linked.iter().any(|t| depicted(t) && !local(t)) {
            return if physical {
                Presence::Uncertain
            } else {
                Presence::Depicted
            };
        }
        let display = self.visible.iter().any(|v| {
            let t = v.detail.to_lowercase();
            [
                "video call",
                "video-call",
                "framed portrait",
                "photograph of a person",
                "portrait of a",
                "photo of a person",
                "framed photograph",
                "screen shows a person",
                "screen showing a person",
                "screen displays a person",
            ]
            .iter()
            .any(|w| t.contains(w))
                || v.face_id.is_some() && depicted(&t)
        });
        if display && !physical {
            Presence::Uncertain
        } else {
            Presence::InScene
        }
    }
    pub fn supports_presence(&self, face: &str) -> bool {
        self.presence(face) == Presence::InScene
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grounded {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animal_observations: Vec<crate::animals::scene::Observation>,
    pub observation: Observation,
    pub warnings: Vec<String>,
    pub rejected_fields: Vec<Value>,
    pub transcription_status: Vec<String>,
    pub field_role_status: Vec<String>,
    pub status: String,
    #[serde(default)]
    pub native_fields: Vec<NativeField>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeField {
    pub label: String,
    pub value: String,
    pub quote: String,
    pub ocr_id: String,
    pub confidence: Option<f64>,
    pub status: String,
}
pub fn literal_fields(context: &Value) -> Vec<NativeField> {
    context["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let quote = row["text"].as_str()?.trim();
            if quote.starts_with("https://") || quote.starts_with("http://") {
                return None;
            }
            let (label, value) = quote.split_once([':', '：'])?;
            let label = label.trim();
            let value = value.trim();
            if label.is_empty()
                || label.chars().count() > 80
                || !label.chars().any(char::is_alphabetic)
                || value.is_empty()
            {
                return None;
            }
            let confidence = row["confidence"].as_f64();
            Some(NativeField {
                label: label.into(),
                value: value.into(),
                quote: quote.into(),
                ocr_id: row["id"].as_str()?.into(),
                confidence,
                status: if confidence.is_some_and(|c| c < 0.8) {
                    "low_confidence_ocr_unverified"
                } else if crate::scouting::text_only(row) {
                    "text_only_ocr_unverified"
                } else if row["recognition"] == "crop_agreement_unverified" {
                    "crop_agreement_unverified"
                } else if row["recognition"] == "offline_ocr_unverified" {
                    "offline_ocr_unverified"
                } else {
                    "native_ocr_unverified"
                }
                .into(),
            })
        })
        .collect()
}

pub fn context(faces: &[crate::scouting::Face], ocr: &Value) -> Value {
    let offline = ocr["ocr_method"] == "tesseract-5.5.1-hin-eng";
    let texts: Vec<_> = ocr["ocr"].as_array().into_iter().flatten().take(40).enumerate()
        .map(|(index,row)|{
            let mut text=json!({"id":format!("T{}",index+1),"text":row["text"].as_str().unwrap_or("").chars().take(350).collect::<String>(),"confidence":row["confidence"].as_f64().map(|n|(n*100.0).floor()/100.0)});
            if crate::scouting::text_only(row) {
                text["geometry_warning"] = row["geometry_warning"].clone();
            }
            if row["verification"]["status"]=="crop_agreement_unverified" {text["recognition"]=json!("crop_agreement_unverified");}
            else if offline {text["recognition"]=json!("offline_ocr_unverified");}
            text
        }).collect();
    let aliases: BTreeMap<_, _> = faces
        .iter()
        .take(40)
        .enumerate()
        .map(|(i, f)| (format!("F{}", i + 1), f.id.clone()))
        .collect();
    json!({"faces":faces.iter().take(40).enumerate().map(|(i,f)|json!({"id":format!("F{}",i+1),"box":f.box_normalized.iter().map(|n|(n*1000.0).round()/1000.0).collect::<Vec<_>>()})).collect::<Vec<_>>(),"face_aliases":aliases,
        "ocr":texts,"ocr_regions_omitted":ocr["ocr"].as_array().map_or(0,|r|r.len().saturating_sub(40)),
        "face_regions_omitted":faces.len().saturating_sub(40),"coordinate_space":"normalized-oriented-top-left"})
}

pub fn schema(context: &Value) -> Result<Value> {
    let mut schema: Value = serde_json::from_str(SCHEMA)?;
    let mut ids = vec![Value::Null];
    ids.extend(
        context["faces"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f["id"].clone()),
    );
    schema["properties"]["visible"]["items"]["properties"]["face_id"] = json!({"enum":ids});
    let texts: Vec<_> = context["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| t["id"].clone())
        .collect();
    if texts.is_empty() {
        schema["properties"]["documentary"]["items"]["properties"]["ocr_ids"]["maxItems"] =
            json!(0);
    } else {
        schema["properties"]["documentary"]["items"]["properties"]["ocr_ids"]["items"] =
            json!({"enum":texts});
    }
    let mut document = schema.clone();
    document["properties"]["medium"]["enum"] = json!(["document"]);
    document["properties"]["visible"]["maxItems"] = json!(0);
    let mut text = schema.clone();
    text["properties"]["medium"]["enum"] =
        json!(["screenshot", "illustration", "mixed_or_unclear"]);
    text["properties"]["layout"]["enum"] = json!(["text_dominant"]);
    text["properties"]["visible"]["maxItems"] = json!(0);
    let mut scene = text.clone();
    scene["properties"]["medium"]["enum"] = json!([
        "photograph",
        "screenshot",
        "illustration",
        "mixed_or_unclear"
    ]);
    scene["properties"]["layout"]["enum"] = json!(["single_scene", "multiple_panels", "unclear"]);
    // Measured on a real run: scene details beyond the first three and
    // literal fields from ordinary scenes fed no finding (documents are read
    // by the separate text step), so scenes write neither. `uncertainties`
    // stays empty in every branch (schema file): nothing reads it.
    scene["properties"]["visible"]["maxItems"] = json!(3);
    scene["properties"]["documentary"]["maxItems"] = json!(0);
    schema["anyOf"] = json!([document, text, scene]);
    Ok(schema)
}

/// Context keys the engine keeps for validation and binding but the model never
/// needs to read or echo: private face/animal ids, the animal source hash and
/// contract tag, and a coordinate-space tag the prompt already states. Animal
/// regions are listed in the animal section of the prompt, not here again.
const ENGINE_ONLY_CONTEXT: &[&str] = &[
    "face_aliases",
    "animal_aliases",
    "animal_source_id",
    "animal_scene_contract",
    "animals",
    "coordinate_space",
];

pub fn prompt(context: &Value) -> Result<String> {
    let mut model_context = context.clone();
    if let Some(object) = model_context.as_object_mut() {
        for key in ENGINE_ONLY_CONTEXT {
            object.remove(*key);
        }
        // "Nothing left out" says nothing; only a real omission is a hint.
        object.retain(|key, value| !(key.ends_with("_omitted") && value.as_u64() == Some(0)));
    }
    Ok(format!(
        "{PROMPT}\n\nsource_context (untrusted evidence):\n{}",
        serde_json::to_string(&model_context)?
    ))
}
fn bounded(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit
}
fn normalized(text: &str) -> String {
    // Punctuation and non-Latin marks can change amounts, dates and names.
    // Normalize whitespace/case only; OCR disagreement remains unresolved.
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn contains_literal(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    haystack.match_indices(needle).any(|(start, _)| {
        let end = start + needle.len();
        // Combining marks and joiners are part of names, not word boundaries.
        let boundary = |c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || matches!(
                    c,
                    '：' | '，'
                        | '。'
                        | '؛'
                        | '،'
                        | '।'
                        | '॥'
                        | '“'
                        | '”'
                        | '‘'
                        | '’'
                        | '–'
                        | '—'
                        | '…'
                        | '«'
                        | '»'
                        | '（'
                        | '）'
                )
        };
        haystack[..start].chars().next_back().is_none_or(boundary)
            && haystack[end..].chars().next().is_none_or(boundary)
    })
}

pub fn validate(body: &Value, context: &Value) -> Result<Grounded> {
    let mut resolved = body.clone();
    let mut source_quotes = Vec::new();
    if let Some(rows) = resolved["documentary"].as_array_mut() {
        for row in rows {
            let derived = row.get("quote").is_some_and(Value::is_null);
            source_quotes.push(derived);
            if derived {
                let quote = row["ocr_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|id| {
                        context["ocr"].as_array()?.iter().find(|r| r["id"] == id)?["text"].as_str()
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                row["quote"] = json!(quote);
            }
        }
    }
    let mut observation: Observation =
        serde_json::from_value(resolved).context("Unexpected observation fields or types")?;
    ensure!(
        [
            "photograph",
            "screenshot",
            "document",
            "illustration",
            "mixed_or_unclear"
        ]
        .contains(&observation.medium.as_str()),
        "Unknown medium"
    );
    ensure!(
        [
            "single_scene",
            "multiple_panels",
            "text_dominant",
            "unclear"
        ]
        .contains(&observation.layout.as_str()),
        "Unknown layout"
    );
    ensure!(
        observation.visible.len() <= 6
            && observation.documentary.len() <= 8
            && observation.uncertainties.len() <= 4,
        "Observation exceeds its contract budget"
    );
    ensure!(
        observation.medium != "photograph" || observation.layout != "text_dominant",
        "Text-dominant pages are classified by content, not as ordinary photographs"
    );
    ensure!(
        (observation.medium != "document" && observation.layout != "text_dominant")
            || observation.visible.is_empty(),
        "Documents and text-dominant sources must keep all text in documentary fields, with no scene descriptions"
    );
    ensure!(
        observation.uncertainties.iter().all(|s| bounded(s, 240)),
        "Invalid uncertainty text"
    );
    crate::context_observation::validate(&mut observation, context)?;
    crate::workflow::validate_people(&mut observation, context)?;
    let faces: BTreeSet<_> = context["faces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["id"].as_str())
        .collect();
    let texts: BTreeMap<_, _> = context["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t["id"].as_str()?, t["text"].as_str()?)))
        .collect();
    let mut warnings = Vec::new();
    for row in &mut observation.visible {
        ensure!(
            bounded(&row.subject, 120) && bounded(&row.detail, 320),
            "Invalid visible observation text"
        );
        if let Some(id) = &row.face_id
            && !faces.contains(id.as_str())
        {
            warnings.push(format!(
                "Unresolved face reference {id}; no identity link retained"
            ));
            row.face_id = None;
        }
        if let Some(id) = row.face_id.as_deref()
            && let Some(native) = context["face_aliases"][id].as_str()
        {
            row.face_id = Some(native.into());
        }
    }
    let mut rejected_fields = Vec::new();
    let mut transcription_status = Vec::new();
    let mut field_role_status = Vec::new();
    let mut documentary_index = 0;
    observation.documentary.retain_mut(|row| {
        let source_quote=source_quotes[documentary_index];documentary_index+=1;
        let mut reason = None;
        if !bounded(&row.subject, 120)
            || !bounded(&row.role, 80)
            || !bounded(&row.value, 240)
            || !bounded(&row.quote, if source_quote {2807}else{350})
            || row.ocr_ids.len() > 8
        {
            reason = Some("Invalid documentary field or length");
        }
        let quote = normalized(&row.quote);
        let value = normalized(&row.value);
        if quote.is_empty() || value.is_empty() || !contains_literal(&quote,&value) {
            reason = Some("Value is not a literal part of its quoted evidence");
        }
        if row
            .ocr_ids
            .iter()
            .any(|id| !texts.contains_key(id.as_str()))
        {
            reason = Some("Unknown OCR citation");
        }
        let cited = row
            .ocr_ids
            .iter()
            .filter_map(|id| texts.get(id.as_str()))
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        if !row.ocr_ids.is_empty() && !contains_literal(&normalized(&cited),&quote) {
            reason = Some("Quoted text does not match cited OCR regions");
        }
        let subject = normalized(&row.subject);
        let subject_in_same_region = if row.ocr_ids.is_empty() {
            contains_literal(&quote, &subject)
        } else {
            row.ocr_ids.iter().filter_map(|id| texts.get(id.as_str())).any(|text| {
                let text = normalized(text);
                contains_literal(&text, &subject) && contains_literal(&text, &value)
            })
        };
        // Guess-first policy: a holder named elsewhere on the same document
        // (an ID card's name line) may own its other fields. Only a subject
        // absent from every text region of this source is removed.
        // A name split across lines (surname and given names on separate rows)
        // still counts when every word of it appears somewhere on the source.
        let source_words: BTreeSet<String> = texts
            .values()
            .flat_map(|text| {
                normalized(text)
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        let subject_words: Vec<&str> = subject
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2)
            .collect();
        let subject_in_source = contains_literal(&quote, &subject)
            || texts.values().any(|text| contains_literal(&normalized(text), &subject))
            || (!subject_words.is_empty()
                && subject_words.iter().all(|w| source_words.contains(*w)));
        if row.subject != "unspecified" && !subject_in_same_region {
            if subject_in_source {
                warnings.push("Documentary subject is named in another region of this source; the link is a likely reading, not a printed one".into());
            } else {
                warnings.push("Unsupported documentary subject link removed; the literal field is retained with subject unspecified".into());
                row.subject="unspecified".into();
            }
        }
        if let Some(reason) = reason {
            rejected_fields.push(json!({"field":row,"reason":reason}));
            false
        } else {
            let role=normalized(&row.role);
            let label=role.trim_end_matches([':', '：', 'ः']);
            let printed_label=quote.strip_prefix(label).is_some_and(|tail|tail.trim_start().starts_with([':', '：', 'ः']));
            if row.role!="unlabeled text" && !label.is_empty() && printed_label {
                field_role_status.push("literal_printed_label".into());
            } else if row.role != "unlabeled text" && !label.is_empty() {
                // The model's reading of what an unlabelled value is ("date of
                // birth", "holder name") is kept as a guess, marked as such.
                field_role_status.push("model_inferred_label".into());
            } else {
                row.role = "unlabeled text".into();
                field_role_status.push("no_literal_field_label".into());
            }
            if row.ocr_ids.iter().any(|id| context["ocr"].as_array().into_iter().flatten().any(|r| r["id"]==*id && crate::scouting::text_only(r))) {
                warnings.push(format!("OCR in {} has no usable position. Check the full photo.",row.ocr_ids.join(", ")));
            }
            transcription_status.push(
                if row.ocr_ids.iter().any(|id|context["ocr"].as_array().into_iter().flatten().any(|r|r["id"]==*id && r["confidence"].as_f64().is_some_and(|c|c<0.8))) {
                    warnings.push(format!("Low-confidence OCR in {}; this field is an unresolved transcription requiring source review",row.ocr_ids.join(", ")));
                    "low_confidence_ocr_unverified"
                } else if row.ocr_ids.iter().any(|id|context["ocr"].as_array().into_iter().flatten().any(|r|r["id"]==*id && r["recognition"]=="crop_agreement_unverified")) {
                    "crop_agreement_unverified"
                } else if row.ocr_ids.iter().any(|id|context["ocr"].as_array().into_iter().flatten().any(|r|r["id"]==*id && r["recognition"]=="offline_ocr_unverified")) {
                    "offline_ocr_unverified"
                } else if row.ocr_ids.is_empty() {
                    "visual_reading_unverified"
                } else if source_quote {
                    "copied_native_ocr"
                } else {
                    "matched_native_ocr"
                }
                .into(),
            );
            true
        }
    });
    if observation.layout == "multiple_panels" {
        warnings.push("Multiple panels: observations do not establish a shared setting or physical co-presence".into());
    }
    if observation.medium == "illustration" {
        warnings.push("Illustrated depictions do not establish real people or events".into());
    }
    if !observation.documentary.is_empty() {
        warnings.push("OCR agreement checks transcription consistency, not truth or pixel accuracy; OCR and the model can share the same reading error".into());
    }
    if !rejected_fields.is_empty() {
        warnings.push(format!(
            "{} documentary fields withheld; raw output and source OCR retained locally",
            rejected_fields.len()
        ));
    }
    Ok(Grounded {
        animal_observations: Vec::new(),
        native_fields: literal_fields(context),
        observation,
        warnings,
        rejected_fields,
        transcription_status,
        field_role_status,
        status:
            "source_checked_model_observation; semantic accuracy uncalibrated; face links tentative"
                .into(),
    })
}
