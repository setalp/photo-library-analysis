use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

mod transport;
use transport::{Deadline, Transport};

const READER_DOMAIN: &str = "TextRecognition.CRImageReaderError";

/// Whether a reply (or one multistage stage result) reports a Vision OCR backend failure.
pub(crate) fn vision_reader_failed(response: &Value) -> bool {
    response["error"].as_str().is_some_and(|message| {
        response["error_domain"].as_str().map_or_else(
            || message.contains(READER_DOMAIN),
            |domain| domain == READER_DOMAIN,
        )
    })
}

/// Serializes a JSON schema for the inference worker, keeping each object's
/// `properties` in the order of its `required` list.
///
/// The worker's grammar emits properties in schema-text order, so this order is
/// the order in which the model writes its answer. `serde_json::Value` sorts
/// keys alphabetically; sending `schema.to_string()` would make the model write,
/// for example, a summary before the assessments it summarizes. Properties not
/// named in `required` follow in alphabetical order.
pub fn schema_text(schema: &Value) -> String {
    fn write(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let order: Vec<&str> = map
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                out.push('{');
                for (index, (key, item)) in map.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::String(key.clone()).to_string());
                    out.push(':');
                    match (key.as_str(), item) {
                        ("properties", Value::Object(properties)) => {
                            let mut keys: Vec<&String> = properties.keys().collect();
                            keys.sort_by_key(|key| {
                                order
                                    .iter()
                                    .position(|name| name == key)
                                    .unwrap_or(usize::MAX)
                            });
                            out.push('{');
                            for (index, key) in keys.into_iter().enumerate() {
                                if index > 0 {
                                    out.push(',');
                                }
                                out.push_str(&Value::String(key.clone()).to_string());
                                out.push(':');
                                write(&properties[key], out);
                            }
                            out.push('}');
                        }
                        _ => write(item, out),
                    }
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    write(schema, &mut out);
    out
}

#[derive(Debug)]
pub struct TransportFailure(pub String);
impl std::fmt::Display for TransportFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TransportFailure {}
pub fn stopped(reason: &str) -> anyhow::Error {
    TransportFailure(reason.into()).into()
}

/// A native worker exited mid-stage. Committed evidence is saved, so the
/// pipeline recovers by restarting the stage rather than failing the run.
/// The worker answered, but with an error for this request. The process is
/// healthy, so callers may record the failure and continue with other entries.
#[derive(Debug)]
pub struct WorkerReported(pub String);
impl std::fmt::Display for WorkerReported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Worker failed: {}", self.0)
    }
}
impl std::error::Error for WorkerReported {}

#[derive(Debug)]
pub struct NativeWorkerStopped(pub &'static str);
impl std::fmt::Display for NativeWorkerStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for NativeWorkerStopped {}

/// Stable code a worker attaches to a measurement row whose input cannot fit the
/// model context. Only this code justifies trimming whole evidence rows.
pub const INPUT_TOO_LONG: &str = "input_too_long";

/// Whether a measurement row reports [`INPUT_TOO_LONG`].
pub fn reports_input_too_long(row: &serde_json::Value) -> bool {
    row["error_code"] == INPUT_TOO_LONG
}

#[derive(Debug)]
pub struct OcrUnavailable;
impl std::fmt::Display for OcrUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Apple Vision OCR could not recover. Completed evidence is saved and the remaining text requests can be resumed.")
    }
}
impl std::error::Error for OcrUnavailable {}

/// Each CLI owns a process group so stopping the app also stops native/model
/// children, including a child that is still starting. SQLite checkpoints survive.
pub fn install_shutdown_handlers() -> Result<()> {
    #[cfg(unix)]
    {
        extern "C" fn stop(_: libc::c_int) {
            unsafe {
                // Async-signal-safe; only this engine's isolated group is retired.
                libc::kill(-libc::getpid(), libc::SIGKILL);
                libc::_exit(143);
            }
        }
        unsafe {
            libc::setpgid(0, 0);
            ensure!(
                libc::getpgrp() == libc::getpid(),
                "Cannot isolate worker process group"
            );
            libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
            libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        }
    }
    Ok(())
}

pub struct Worker {
    program: PathBuf,
    arguments: Vec<String>,
    child: Child,
    transport: Option<Transport>,
    pub version: String,
    ready: Box<Value>,
    healthy: bool,
    offline_ocr: bool,
    offline_ocr_remaining: usize,
}

impl Worker {
    pub fn start_bounded(path: &Path, args: &[String], timeout: Duration) -> Result<Self> {
        ensure!(!timeout.is_zero(), "Worker startup allowance exhausted");
        Self::start_with_timeout(path, args, timeout.min(Duration::from_secs(240)))
    }
    pub fn start(path: &Path, args: &[String]) -> Result<Self> {
        Self::start_with_timeout(path, args, Duration::from_secs(240))
    }

    fn start_with_timeout(path: &Path, args: &[String], timeout: Duration) -> Result<Self> {
        let deadline = Deadline::new(timeout);
        let mut child = Command::new(path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| stopped(&format!("Cannot start {}: {error}", path.display())))?;
        let input = child.stdin.take().context("Worker has no stdin")?;
        let output = child.stdout.take().context("Worker has no stdout")?;
        let transport = match Transport::new(input, output) {
            Ok(transport) => transport,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(stopped(&format!("Cannot configure worker pipes: {error}")));
            }
        };
        let mut worker = Self {
            program: path.to_path_buf(),
            arguments: args.to_vec(),
            child,
            transport: Some(transport),
            version: String::new(),
            ready: Box::new(Value::Null),
            healthy: true,
            offline_ocr: false,
            offline_ocr_remaining: 0,
        };
        let ready = worker.read(&deadline)?;
        if let Some(error) = ready["error"].as_str() {
            anyhow::bail!("Worker failed to initialize: {error}");
        }
        worker.version = ready["ready"]
            .as_str()
            .context("Worker did not supply a ready version")?
            .into();
        worker.offline_ocr = ready["ocr_fallback"] == "tesseract";
        worker.ready = Box::new(ready);
        Ok(worker)
    }

    fn read(&mut self, deadline: &Deadline) -> Result<Value> {
        let result = self
            .transport
            .as_mut()
            .context("Worker is retired")?
            .read(deadline);
        if result.is_err() {
            self.retire();
        }
        result
    }

    pub fn request(&mut self, value: &Value, seconds: u64) -> Result<Value> {
        if self.offline_ocr
            && value["operation"] == "scout"
            && value["ocr"] == true
            && value["faces"] != true
            && value.get("ocr_backend").is_none()
        {
            return self.request_scout_ocr(value, Duration::from_secs(seconds));
        }
        let start = Instant::now();
        let mut response = self.request_raw(value, seconds)?;
        let is_ocr = value["operation"] == "verify-ocr"
            || (value["operation"] == "scout" && value["ocr"] == true);
        if is_ocr && vision_reader_failed(&response) {
            let deadline = Duration::from_secs(seconds);
            let left = || deadline.saturating_sub(start.elapsed());
            // Drop the failed process and its Vision state before loading a
            // replacement. Retry this source only, within its original deadline.
            if left().is_zero() {
                self.retire();
                return Err(OcrUnavailable.into());
            }
            self.restart(left()).context(OcrUnavailable)?;
            if left().is_zero() {
                self.retire();
                return Err(OcrUnavailable.into());
            }
            response = self
                .request_with_timeout(value, left())
                .context(OcrUnavailable)?;
            if vision_reader_failed(&response) {
                self.retire();
                return Err(OcrUnavailable.into());
            }
            if response.get("error").is_none() {
                response["ocr_worker_restarted"] = Value::Bool(true);
            }
        }
        if let Some(error) = response.get("error") {
            return Err(WorkerReported(error.to_string()).into());
        }
        Ok(response)
    }

    fn request_scout_ocr(&mut self, value: &Value, timeout: Duration) -> Result<Value> {
        let start = Instant::now();
        let fallback_reason;
        let mut remaining = self.offline_ocr_remaining;
        if remaining == 0 {
            // Leave time for an independent reader, including a new process
            // if the Vision request took down the original worker.
            let vision_timeout = (timeout / 2).min(Duration::from_secs(45));
            match self.request_with_timeout(value, vision_timeout) {
                Ok(response) if vision_reader_failed(&response) => {
                    fallback_reason = "apple_vision_reader_error"
                }
                Err(error) if error.is::<TransportFailure>() => {
                    fallback_reason = "apple_vision_timeout_or_exit"
                }
                Ok(response) => {
                    if let Some(error) = response.get("error") {
                        return Err(WorkerReported(error.to_string()).into());
                    }
                    return Ok(response);
                }
                Err(error) => return Err(error),
            }
            remaining = 17;
        } else {
            fallback_reason = "apple_vision_recent_outage";
        }
        let left = || timeout.saturating_sub(start.elapsed());
        if !self.is_alive()? {
            self.restart(left().min(Duration::from_secs(10)))
                .context(OcrUnavailable)?;
        }
        if left().is_zero() || !self.offline_ocr {
            return Err(OcrUnavailable.into());
        }
        let mut offline = value.clone();
        offline["ocr_backend"] = Value::String("tesseract".into());
        let mut response = self
            .request_with_timeout(&offline, left())
            .context(OcrUnavailable)?;
        if response.get("error").is_some() {
            return Err(anyhow::anyhow!("Offline OCR failed: {}", response["error"])
                .context(OcrUnavailable));
        }
        if response["ocr_method"] != "tesseract-5.5.1-hin-eng" || !response["ocr"].is_array() {
            return Err(
                anyhow::anyhow!("Offline OCR returned an incompatible result")
                    .context(OcrUnavailable),
            );
        }
        self.offline_ocr_remaining = remaining - 1;
        response["ocr_fallback_reason"] = Value::String(fallback_reason.into());
        Ok(response)
    }

    pub(crate) fn offline_ocr_available(&self) -> bool {
        self.offline_ocr
    }
    pub fn request_raw(&mut self, value: &Value, seconds: u64) -> Result<Value> {
        self.request_with_timeout(value, Duration::from_secs(seconds))
    }

    /// Exact remaining occupancy for the dossier's independently frozen budget.
    pub fn request_bounded(&mut self, value: &Value, timeout: Duration) -> Result<Value> {
        ensure!(!timeout.is_zero(), "Worker request allowance exhausted");
        self.request_with_timeout(value, timeout)
    }

    fn request_with_timeout(&mut self, value: &Value, timeout: Duration) -> Result<Value> {
        let inlined;
        let value = if self.prompt_prefix() {
            value
        } else {
            inlined = inline_prefix(value);
            &inlined
        };
        self.validate_request_capabilities(value)?;
        let deadline = Deadline::new(timeout);
        let result = self
            .transport
            .as_mut()
            .ok_or_else(|| stopped("Worker is retired"))?
            .request(value, &deadline);
        if result.is_err() {
            self.retire();
        }
        result
    }
    fn validate_request_capabilities(&self, value: &Value) -> Result<()> {
        let requests: Vec<&Value> =
            if let Some(rows) = value["measure"].as_array().or(value["batch"].as_array()) {
                rows.iter().collect()
            } else {
                vec![value]
            };
        for request in requests {
            if request.get("crop").is_some_and(|crop| !crop.is_null()) {
                ensure!(
                    self.ready["image_crop"] == true,
                    "Worker cannot crop request images"
                );
            }
            if request
                .get("marks")
                .is_some_and(|marks| marks.as_array().is_some_and(|m| !m.is_empty()))
            {
                ensure!(
                    self.ready["image_marks"] == true,
                    "Worker cannot mark request images; update the inference worker"
                );
            }
            if let Some(reasoning) = request.get("reasoning") {
                ensure!(
                    self.ready["reasoning_profiles"]
                        .as_array()
                        .is_some_and(|profiles| profiles.contains(&reasoning["profile"]))
                        && self.ready["reasoning_template_sha256"] == reasoning["template_sha256"],
                    "Worker lacks the requested pinned reasoning capability"
                );
            }
        }
        Ok(())
    }
    /// The pinned thinking capability for text-only requests, when this worker
    /// advertises it. Callers must be ready to repeat the request without it.
    pub(crate) fn reasoning(&self, profile: &str, max_tokens: usize) -> Option<Value> {
        let template = self.ready["reasoning_template_sha256"].as_str()?;
        self.ready["reasoning_profiles"]
            .as_array()?
            .iter()
            .any(|p| p == profile)
            .then(|| json!({"profile":profile,"max_tokens":max_tokens,"template_sha256":template}))
    }
    /// Whether the worker places a request's shared `prefix` before its image
    /// and caches that prefix's prefill across requests.
    pub(crate) fn prompt_prefix(&self) -> bool {
        self.ready["prompt_prefix"] == true
    }
    pub fn is_alive(&mut self) -> Result<bool> {
        Ok(self.healthy && self.child.try_wait()?.is_none())
    }

    pub(crate) fn restart(&mut self, timeout: Duration) -> Result<()> {
        self.retire();
        let replacement = Self::start_with_timeout(&self.program, &self.arguments, timeout)?;
        ensure!(
            replacement.version == self.version,
            "Worker version changed during recovery"
        );
        *self = replacement;
        Ok(())
    }

    fn retire(&mut self) {
        self.healthy = false;
        let _ = self.child.kill();
        self.transport.take();
        let _ = self.child.wait();
    }
}

/// For a worker without `prompt_prefix`, joins each request's shared `prefix`
/// back onto its prompt: the same text, in the original image-first layout.
fn inline_prefix(value: &Value) -> Value {
    fn inline(request: &mut Value) {
        if let Some(Value::String(prefix)) =
            request.as_object_mut().and_then(|r| r.remove("prefix"))
        {
            let prompt = request["prompt"].as_str().unwrap_or_default();
            request["prompt"] = Value::String(format!("{prefix}\n{prompt}"));
        }
    }
    let mut value = value.clone();
    for envelope in ["batch", "measure"] {
        if let Some(rows) = value.get_mut(envelope).and_then(Value::as_array_mut) {
            rows.iter_mut().for_each(inline);
            return value;
        }
    }
    inline(&mut value);
    value
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.retire();
    }
}

#[cfg(test)]
mod tests {
    use super::schema_text;
    use serde_json::{Value, json};

    #[test]
    fn schema_text_keeps_required_property_order_at_every_level() {
        let schema = json!({"type":"object","required":["zeta","alpha"],"properties":{
            "alpha":{"type":"array","items":{"type":"object","required":["quote","end"],
                "properties":{"end":{"type":"integer"},"quote":{"type":"string"}}}},
            "zeta":{"type":"string"},
            "extra":{"type":"string"}}});
        let text = schema_text(&schema);
        let position = |needle: &str| text.find(needle).unwrap();
        assert!(position("\"zeta\"") < position("\"alpha\""));
        assert!(position("\"alpha\"") < position("\"extra\""));
        assert!(position("\"quote\"") < position("\"end\""));
        // The text is the same schema, only reordered.
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), schema);
    }
}
