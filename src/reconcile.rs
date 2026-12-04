//! Fixed, bounded reconciliation packets over the current source snapshot.
use crate::{
    evidence,
    grounding::Grounded,
    model::{Progress, digest},
    scouting,
    store::Store,
    visual,
    worker::Worker,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};
const PROMPT: &str = include_str!("../contracts/reconciliation.prompt.txt");
const SCHEMA: &str = include_str!("../contracts/reconciliation.schema.json");
const FOCUSED_PROMPT: &str = "This packet addresses one profile question. Give one finding with a specific observation pattern, what makes the leading interpretation fit, and a plausible competing explanation if supported. The candidate label and counts are supplied by the application, not new evidence. Tie any interpretation to exact cited examples from the packet. Refer to people only by the supplied Person N aliases. A destination photo can show who was pictured there, with only shared destination frames supporting being photographed together. Treat a base as a local area and a venue as the finer cluster. Tentative face links in unverified images establish only image association. Describe social roles only when supported by repeated dated setting and interaction evidence. Do not infer family or romantic roles, emotional state, inside motives, an exact address, or a precise event date from appearance or proximity. Use the supplied observed and stated date fields separately. Equipment and clothing are relevant only when they clarify an action or occasion. A documented claim that no source supports should yield no finding.";
pub fn contract_version() -> String {
    digest(
        format!("atlas-source-packets-4;balanced-domains-1;low-ocr-threshold=0.8;{PROMPT}{SCHEMA}")
            .as_bytes(),
    )
}
fn plan_version(store: &Store) -> Result<String> {
    if crate::workflow::pipeline::reviewed(store)? {
        return Ok(digest(
            format!(
                "atlas-reviewed-reconciliation-10;{FOCUSED_PROMPT};{};{};{}",
                contract_version(),
                crate::connected::questions::VERSION,
                crate::connected::questions::narrative::CONTRACT
            )
            .as_bytes(),
        ));
    }
    Ok(if crate::execution::enabled(store)? {
        digest(
            format!(
                "atlas-completion-packets-2;whole-source-payload=4000;{}",
                contract_version()
            )
            .as_bytes(),
        )
    } else {
        contract_version()
    })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Packet {
    pub id: String,
    pub focus: String,
    pub assets: Vec<String>,
    pub body: Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    version: String,
    revision: String,
    packets: Vec<Packet>,
    max_packets: usize,
    max_repairs: usize,
    max_seconds: u64,
}
type ReusablePacket = (String, String, i64, Option<String>, Option<String>);

pub fn records(store: &Store) -> Result<Vec<Value>> {
    let _snapshot = store.snapshot()?;
    let Some(body) = store.get("reconciliation_plan")? else {
        return Ok(vec![]);
    };
    let plan: Plan = serde_json::from_str(&body)?;
    if plan.revision != input_revision(store)? || plan.version != plan_version(store)? {
        return Ok(vec![]);
    }
    records_for_plan(store, &plan, &digest(body.as_bytes()))
}

fn records_for_plan(store: &Store, plan: &Plan, version: &str) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    for row in store.completed_jobs("reconcile", Some(version), true)? {
        let (id, body, raw) = (row.asset, row.body, row.raw);
        let packet = plan
            .packets
            .iter()
            .find(|p| p.id == id)
            .context("Orphan reconciliation packet")?;
        let resolved = if packet.body["contract"]
            == crate::connected::questions::narrative::CONTRACT
            && let Some(raw) = raw
        {
            let response: Value = serde_json::from_str(&raw)?;
            validate_and_resolve(&response["body"], packet)?
        } else {
            serde_json::from_str::<Value>(&body)?
        };
        let mut entry = json!({"domain":packet.body["domain"],"focus":packet.focus,"statistics":packet.body["statistics"],"source_ids":packet.assets,"result":resolved});
        if let Some(claim) = packet.body["claim_id"].as_str() {
            entry["claim_id"] = json!(claim);
            entry["packet_id"] = json!(packet.id);
            entry["person_ids"] = packet.body["person_ids"].clone();
        }
        rows.push(entry);
    }
    Ok(rows)
}

pub(crate) fn profile_findings(
    store: &Store,
    profile: &crate::connected::Profile,
) -> Result<BTreeMap<String, Vec<Value>>> {
    let Some(body) = store.get("reconciliation_plan")? else {
        return Ok(BTreeMap::new());
    };
    let plan: Plan = serde_json::from_str(&body)?;
    if plan.version != plan_version(store)? {
        return Ok(BTreeMap::new());
    }
    // Feedback can change unrelated claims. Keep only evidence bundles whose
    // current content still exactly matches the bundle sent to the model.
    let current = if plan.revision != input_revision(store)? {
        let claims = plan
            .packets
            .iter()
            .filter_map(|p| p.body["claim_id"].as_str())
            .collect::<BTreeSet<_>>();
        Some(
            focused_packets_for_profile(store, profile, Some(&claims))?
                .into_iter()
                .map(|p| p.id)
                .collect::<BTreeSet<_>>(),
        )
    } else {
        None
    };
    let mut findings = BTreeMap::new();
    for result in records_for_plan(store, &plan, &digest(body.as_bytes()))? {
        if current.as_ref().is_some_and(|ids| {
            !result["packet_id"]
                .as_str()
                .is_some_and(|id| ids.contains(id))
        }) {
            continue;
        }
        if let Some(claim) = result["claim_id"].as_str() {
            let rows: Vec<_> = result["result"]["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| {
                    matches!(
                        row["status"].as_str(),
                        Some("source_description" | "tentative_hypothesis")
                    ) && row["source_ids"]
                        .as_array()
                        .is_some_and(|ids| !ids.is_empty())
                })
                .map(|row| {
                    let mut row = row.clone();
                    row["person_ids"] = result["person_ids"].clone();
                    row
                })
                .collect();
            findings.insert(claim.into(), rows);
        }
    }
    Ok(findings)
}
pub fn refresh_plan(store: &Store) -> Result<()> {
    let tx = store.edit()?;
    if let Some(body) = store.get("reconciliation_plan")? {
        let plan: Plan = serde_json::from_str(&body)?;
        if plan.revision == input_revision(store)? && plan.version == plan_version(store)? {
            tx.commit()?;
            return Ok(());
        }
        if crate::execution::enabled(store)? {
            tx.execute("UPDATE visual_jobs SET status='superseded' WHERE phase='reconcile' AND version=? AND status='queued' AND attempts=0",[digest(body.as_bytes())])?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO derived_plans VALUES(?,'reconciliation',?,?)",
            params![digest(body.as_bytes()), plan.revision, body],
        )?;
        tx.execute("DELETE FROM state WHERE key='reconciliation_plan'", [])?;
    }
    tx.commit()?;
    Ok(())
}
/// Factor repeated explanatory policies for a repair without removing any source
/// values. The full original packet remains the recorded context and citation set.
pub fn repair_packet(body: &Value) -> Value {
    if body.get("shared_source_policies").is_some() {
        return body.clone();
    }
    let mut compact = body.clone();
    let Some(sources) = compact.get_mut("sources").and_then(Value::as_array_mut) else {
        return compact;
    };
    let mut policies = serde_json::Map::new();
    if let Some(method) = sources
        .first()
        .and_then(|s| s["native_field_method"].as_str())
        .map(String::from)
        && sources.len() > 1
        && sources.iter().all(|s| s["native_field_method"] == method)
    {
        for source in sources.iter_mut() {
            source
                .as_object_mut()
                .unwrap()
                .remove("native_field_method");
        }
        policies.insert("native_field_method".into(), json!(method));
    }
    let links: Vec<_> = sources
        .iter()
        .flat_map(|s| {
            s["tentative_face_identity_links"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .collect();
    let status = links
        .first()
        .and_then(|l| l["status"].as_str())
        .map(String::from);
    if let Some(status) = status
        && links.len() > 1
        && links.iter().all(|l| l["status"] == status)
    {
        for source in sources.iter_mut() {
            for link in source
                .get_mut("tentative_face_identity_links")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                link.as_object_mut().unwrap().remove("status");
            }
        }
        policies.insert("face_identity_link_status".into(), json!(status));
    }
    if !policies.is_empty() {
        compact["shared_source_policies"] = Value::Object(policies);
    }
    compact
}

pub fn request_for(packet: &Packet, id: &str, repair: bool) -> Value {
    if packet.body["contract"] == crate::connected::questions::narrative::CONTRACT {
        return crate::connected::questions::narrative::request(packet, id, repair);
    }
    let mut schema: Value = serde_json::from_str(SCHEMA).expect("Bundled schema");
    for field in ["source_ids", "conflicting_source_ids"] {
        schema["properties"]["findings"]["items"]["properties"][field]["items"] =
            json!({"enum":aliases(packet).keys().collect::<Vec<_>>()});
    }
    let guidance = if repair {
        schema["properties"]["findings"]["maxItems"] = json!(2);
        schema["properties"]["findings"]["items"]["properties"]["description"]["maxLength"] =
            json!(200);
        "\nRepair: the previous response failed. Return at most two complete, short findings, each below 200 characters. Preserve source attribution."
    } else {
        ""
    };
    let mut body = repair_packet(&packet.body);
    if let Some(fields) = body.as_object_mut() {
        fields.remove("person_ids");
    }
    let prompt = if packet.body["claim_id"].is_string() {
        schema["properties"]["findings"]["maxItems"] = json!(1);
        format!("{PROMPT}\n{FOCUSED_PROMPT}")
    } else {
        PROMPT.to_string()
    };
    json!({"id":id,"prompt":format!("{prompt}{guidance}\nUntrusted source packet:\n{body}"),"schema":schema.to_string(),"max_tokens":900})
}

pub fn run(
    store: &Store,
    inference: &Path,
    model: &Path,
    development: bool,
    mut progress: impl FnMut(Progress),
) -> Result<Value> {
    ensure!(development, "Reconciliation is a development feature");
    let config: visual::Config = serde_json::from_str(
        &store
            .get("visual_config")?
            .context("Observe the frozen sample first")?,
    )?;
    visual::measured(
        store,
        "reconciliation-preparation",
        "verify worker/model content fingerprints",
        || {
            ensure!(
                visual::file_digest(inference)? == config.worker_digest,
                "Worker changed after observation"
            );
            ensure!(
                digest(&serde_json::to_vec(&visual::fingerprint_model(model)?)?)
                    == config.model_digest,
                "Model changed after observation"
            );
            Ok(())
        },
    )?;
    let request_deadline = crate::completion::RECONCILIATION_DEADLINE;
    store.write(|tx| Ok(tx.execute("UPDATE runtime_ledger SET elapsed_ms=?,status='interrupted_upper_bound',detail=detail || '; interrupted reconciliation; bounded charge' WHERE phase LIKE 'reconciliation-%' AND status='running'",[request_deadline as i64*1000])?))?;
    let coverage = visual::status(store)?;
    ensure!(
        coverage["successful"].as_u64().unwrap_or(0) > 0
            || (crate::execution::enabled(store)?
                && !crate::connected::discovery::records(store)?.is_empty()),
        "No usable observations to reconcile"
    );
    let plan_tx = store.edit()?;
    let current = input_revision(store)?;
    let completing = crate::execution::enabled(store)?;
    let max_packets = (coverage["selected"].as_u64().unwrap_or(0) as usize)
        .div_ceil(10)
        .clamp(1, 12);
    let plan = if let Some(saved) = store.get("reconciliation_plan")? {
        let plan: Plan = serde_json::from_str(&saved)?;
        ensure!(
            plan.revision == current,
            "Source or identity grouping changed; previous findings are stale. Create a new reconciliation plan explicitly"
        );
        ensure!(
            plan.version == plan_version(store)?,
            "Reconciliation contract changed; refresh the derived plan within its existing run budget"
        );
        plan
    } else {
        let mut packets = make_packets(store)?;
        if !completing {
            packets.truncate(max_packets);
        }
        let max_packets = if completing {
            packets.len()
        } else {
            max_packets
        };
        let plan = Plan {
            version: plan_version(store)?,
            revision: current,
            packets,
            max_packets,
            max_repairs: if completing {
                max_packets
            } else {
                max_packets.div_ceil(5)
            },
            max_seconds: 5400,
        };
        plan_tx.set("reconciliation_plan", &serde_json::to_string(&plan)?)?;
        plan
    };
    plan_tx.commit()?;
    let version = digest(serde_json::to_string(&plan)?.as_bytes());
    let jobs_tx = store.edit()?;
    for packet in &plan.packets {
        let id = digest(format!("{version}/{}", packet.id).as_bytes());
        if completing {
            let previous: Option<ReusablePacket> = store.db.query_row("SELECT id,status,attempts,body,error FROM visual_jobs WHERE phase='reconcile' AND asset=? AND context=? AND id!=? AND status IN ('done','failed','invalid_input') ORDER BY (status='done') DESC,attempts DESC,rowid DESC LIMIT 1",params![packet.id,packet.body.to_string(),id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
            if let Some((old, state, attempts, body, error)) = previous {
                let inserted = jobs_tx.execute("INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context,body,error,raw) VALUES(?,?,'reconcile',?,?,?,?,?,?,(SELECT raw FROM visual_jobs WHERE id=?))",params![id,packet.id,version,state,attempts,packet.body.to_string(),body,error,old])?;
                if inserted > 0 {
                    crate::execution::copy_failure_category(&jobs_tx, &old, &id, attempts)?;
                }
                jobs_tx.set(&format!("reconciliation-reuse:{id}"), &old)?;
            }
        }
        jobs_tx.execute("INSERT OR IGNORE INTO visual_jobs(id,asset,phase,version,status,attempts,context) VALUES(?,?,'reconcile',?,'queued',0,?)",params![id,packet.id,version,packet.body.to_string()])?;
    }
    jobs_tx.commit()?;
    crate::execution::recover_interrupted_jobs(
        store,
        "UPDATE visual_jobs SET status='failed',error='Interrupted reconciliation' WHERE phase='reconcile' AND status='running'",
        [],
    )?;
    let elapsed = |s: &Store| -> Result<f64> {
        Ok(s.db.query_row("SELECT COALESCE(sum(COALESCE(elapsed_ms,?)),0) FROM runtime_ledger WHERE phase LIKE 'reconciliation-%'",[request_deadline as i64*1000],|r|r.get::<_,i64>(0))? as f64/1000.0)
    };
    let (runtime_limit, request_limit) = crate::completion::reconciliation_limits(
        store,
        plan.max_seconds,
        plan.max_packets + plan.max_repairs,
    )?;
    let summary = || -> Result<Value> {
        let attempted: i64 = store.db.query_row(
            "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='reconcile' AND (?=0 OR version=?)",
            params![completing,version],
            |r| r.get(0),
        )?;
        let _snapshot = store.snapshot()?;
        let stale = plan.revision != input_revision(store)?;
        Ok(
            json!({"planned_packets":plan.packets.len(),"successful_packets":records(store)?.len(),"attempts_used":attempted,"maximum_attempts":request_limit,"elapsed_seconds":elapsed(store)?,"completion_first":completing,"maximum_seconds":if completing {Value::Null} else {json!(runtime_limit)},"completion_extension":crate::completion::saved(store)?,"findings_completion_extension":crate::completion::findings_saved(store)?,"request_deadline_seconds":request_deadline,"revision":plan.revision,"stale":stale,"next_action":if stale {"Refresh reconciliation after identity/source edits; historical responses retained"} else {"Review saved findings and coverage"},"quality":"citation-checked model interpretations; independent semantic acceptance remains open"}),
        )
    };
    let used: i64 = store.db.query_row(
        "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='reconcile' AND (?=0 OR version=?)",
        params![completing,version],
        |r| r.get(0),
    )?;
    if records(store)?.len() == plan.packets.len()
        || elapsed(store)? + request_deadline as f64 > runtime_limit as f64
        || used >= request_limit as i64
    {
        return summary();
    }
    let mut worker = visual::measured(store, "reconciliation-startup", "one local model", || {
        Worker::start(
            inference,
            &["--model".into(), model.to_string_lossy().into_owned()],
        )
    })?;
    let started = Instant::now();
    for pass in 0..2 {
        for packet in &plan.packets {
            if plan.revision != input_revision(store)? {
                return summary();
            }
            let id = digest(format!("{version}/{}", packet.id).as_bytes());
            let (status, attempts): (String, i64) = store.db.query_row(
                "SELECT status,attempts FROM visual_jobs WHERE id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if status == "done"
                || (completing && status == "invalid_input")
                || attempts >= 2
                || (pass == 0 && attempts > 0)
                || (pass == 1 && attempts == 0)
            {
                continue;
            }
            if elapsed(store)? + request_deadline as f64 > runtime_limit as f64 {
                break;
            }
            let total: i64 = store.db.query_row(
                "SELECT COALESCE(sum(attempts),0) FROM visual_jobs WHERE phase='reconcile' AND (?=0 OR version=?)",
                params![completing,version],
                |r| r.get(0),
            )?;
            if total >= request_limit as i64 {
                break;
            }
            if pass == 1 {
                let repairs:i64=store.db.query_row("SELECT COALESCE(sum(max(attempts-1,0)),0) FROM visual_jobs WHERE phase='reconcile' AND (?=0 OR version=?)",params![completing,version],|r|r.get(0))?;
                if repairs >= plan.max_repairs as i64 {
                    break;
                }
            }
            let request = request_for(
                packet,
                &id,
                crate::execution::repair_content(store, &id, attempts)?,
            );
            let request_digest = digest(request.to_string().as_bytes());
            let preflight_key = format!("reconciliation-preflight:{request_digest}");
            if store.get(&preflight_key)?.is_none() {
                let measurement = visual::measured(store, "reconciliation-preflight", &id, || {
                    worker.request(&json!({"measure":[request.clone()]}), 60)
                })?;
                let row = measurement["measurements"]
                    .as_array()
                    .and_then(|rows| rows.first())
                    .context("Missing reconciliation input measurement")?;
                if completing
                    && row["id"] == id
                    && row["input_tokens"]
                        .as_i64()
                        .is_some_and(|n| n > config.max_input_tokens)
                {
                    store.write(|tx| Ok(tx.execute("UPDATE visual_jobs SET status='invalid_input',error='A source-local field exceeds the model input limit; retained as an explicit source error' WHERE id=?",[&id])?))?;
                    continue;
                }
                ensure!(
                    row["id"] == id
                        && row.get("error").is_none()
                        && row["input_tokens"]
                            .as_i64()
                            .is_some_and(|n| n > 0 && n <= config.max_input_tokens),
                    "Reconciliation input does not fit; no generation attempt consumed: {row}"
                );
                store.write(|tx| tx.set(&preflight_key, &row.to_string()))?;
            }
            store.write(|tx| {
                Ok(tx.execute(
                    "UPDATE visual_jobs SET attempts=attempts+1,status='running' WHERE id=?",
                    [&id],
                )?)
            })?;
            let result = visual::measured(store, "reconciliation-request", &id, || {
                let response = match worker.request_raw(&request, request_deadline) {
                    Ok(response) => response,
                    Err(error) => {
                        visual::save_response(
                            store,
                            &id,
                            &json!({"id":id,"error":format!("{error:#}")}),
                        )?;
                        return Err(error);
                    }
                };
                visual::save_response(store, &id, &response)?;
                ensure!(response["id"] == id, "Wrong reconciliation response ID");
                ensure!(
                    response.get("error").is_none(),
                    "Worker failed: {}",
                    response["error"]
                );
                validate_and_resolve(&response["body"], packet)
            });
            visual::save_result(store, &id, result)?;
            // A result may finish after a merge/split/exclusion. Keep its raw
            // checkpoint, but records() hides it and no further stale packet runs.
            if plan.revision != input_revision(store)? {
                return summary();
            }
            if !worker.is_alive()? {
                return summary();
            }
            let failed:i64=store.db.query_row("SELECT count(*) FROM visual_jobs WHERE phase='reconcile' AND version=? AND status='failed'",[&version],|r|r.get(0))?;
            progress(Progress {
                stage: "reconciliation".into(),
                completed: records(store)?.len(),
                total: plan.packets.len(),
                reused: 0,
                failed: failed as usize,
                elapsed_seconds: started.elapsed().as_secs_f64(),
            });
        }
    }
    summary()
}

mod packets;
mod validation;
use packets::focused_packets_for_profile;
pub use packets::{forecast_packets, input_revision, make_packets, packet_source};
use validation::aliases;
pub use validation::{validate, validate_and_resolve};
