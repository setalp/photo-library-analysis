//! Local checks before an expensive fresh import. Selected archives stay compressed.
use crate::{store::Store, worker::Worker};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};

// A 64×64 RGB PNG with four colored quadrants. The probe exercises the real image
// processor, Metal prefill and constrained decoder without reading personal media.
const PROBE_IMAGE: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x40\x00\x00\x00\x40\x08\x02\x00\x00\x00\x25\x0b\xe6\x89\x00\x00\x00\x63\x49\x44\x41\x54\x78\x9c\xed\xcf\x31\x15\x00\x10\x14\x00\x40\x49\xcc\x66\xb3\x10\x42\x88\x28\x84\x10\x16\x21\xec\x32\x18\xfe\x76\xef\x5d\x81\x4b\xa7\xb6\x50\x79\xec\x50\x49\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\x40\xe0\x3b\xd0\x66\x0f\x75\x57\x09\x25\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\xf0\xed\x01\x3f\xfa\x49\x5a\x45\x7c\x5e\x5b\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

fn probe_image(store: &Store, worker: &mut Worker) -> Result<Value> {
    let mut image = tempfile::Builder::new()
        .prefix("runtime-probe-")
        .suffix(".png")
        .tempfile_in(&store.root)?;
    image.write_all(PROBE_IMAGE)?;
    let schema = json!({"type":"object","properties":{"status":{"enum":["ready"]}},"required":["status"],"additionalProperties":false});
    let response = worker.request(
        &json!({"batch":[{"id":"startup-image-check","image":image.path(),"prompt":"Process this image, then return a JSON object with status set to ready.","schema":schema.to_string(),"max_tokens":64}]}),
        240,
    )?;
    if let Some(error) = response["error"].as_str() {
        anyhow::bail!("Image runtime check failed: {error}");
    }
    let rows = response["results"]
        .as_array()
        .context("Image runtime check returned no results")?;
    ensure!(
        rows.len() == 1,
        "Image runtime check returned unexpected results"
    );
    let row = &rows[0];
    if let Some(error) = row["error"].as_str() {
        anyhow::bail!("Image runtime check failed: {error}");
    }
    ensure!(
        row["id"] == "startup-image-check"
            && row["body"] == json!({"status":"ready"})
            && row["input_tokens"]
                .as_u64()
                .is_some_and(|n| (1..=8192).contains(&n))
            && row["output_tokens"]
                .as_u64()
                .is_some_and(|n| (1..=64).contains(&n)),
        "Image runtime check returned an invalid generated response"
    );
    Ok(
        json!({"state":"passed","version":"atlas-image-preflight-1","seconds":response["seconds"],"peak_mlx_bytes":response["peak_mlx_bytes"]}),
    )
}

pub fn available_bytes(path: &Path) -> Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        ensure!(
            unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } == 0,
            "Cannot check workspace free storage"
        );
        let stat = unsafe { stat.assume_init() };
        // statvfs field widths differ between Unix platforms.
        #[allow(clippy::unnecessary_cast)]
        let available = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
        Ok(available)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(u64::MAX)
    }
}
pub fn run(
    store: &Store,
    archives: &[PathBuf],
    native: &Path,
    inference: &Path,
    model: &Path,
) -> Result<Value> {
    run_with_progress(store, archives, native, inference, model, |_| {})
}

pub(crate) fn run_with_progress(
    store: &Store,
    archives: &[PathBuf],
    native: &Path,
    inference: &Path,
    model: &Path,
    mut progress: impl FnMut(crate::model::Progress),
) -> Result<Value> {
    let start = std::time::Instant::now();
    let mut report = |stage: &str, completed, total, failed| {
        progress(crate::model::Progress {
            stage: stage.into(),
            completed,
            total,
            failed,
            reused: 0,
            elapsed_seconds: start.elapsed().as_secs_f64(),
        })
    };
    let unattended = crate::execution::unattended(store)?;
    let mut photos = 0;
    let mut videos = 0;
    let mut largest = 0;
    let mut unsupported = std::collections::BTreeMap::<String, usize>::new();
    let mut unsupported_bytes = 0u64;
    let mut skipped_bytes = 0u64;
    let mut readable = vec![];
    let mut unreadable = vec![];
    let mut unavailable_error = None;
    for (i, path) in archives.iter().enumerate() {
        report("Preflight archives", i, archives.len(), unreadable.len());
        let mut file = crate::inventory::open_archive(path);
        if unattended && file.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(500));
            file = crate::inventory::open_archive(path);
        }
        let mut zip = match file.and_then(|file| Ok(zip::ZipArchive::new(file)?)) {
            Ok(zip) => zip,
            Err(error) if unattended => {
                unreadable.push(json!({"archive":path.file_name(),"error":error.to_string()}));
                if crate::inventory::source_access(&error) {
                    unavailable_error = Some(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        readable.push(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i)?;
            match crate::inventory::photo_only_kind(entry.name()) {
                "still" => {
                    photos += 1;
                    largest = largest.max(entry.size());
                }
                "video" => {
                    videos += 1;
                    skipped_bytes = skipped_bytes.saturating_add(entry.size());
                }
                "other" => {
                    let ext = Path::new(entry.name())
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("(no extension)")
                        .to_ascii_lowercase();
                    *unsupported.entry(ext).or_default() += 1;
                    unsupported_bytes = unsupported_bytes.saturating_add(entry.size());
                }
                _ => {}
            }
        }
    }
    report(
        "Preflight archives",
        archives.len(),
        archives.len(),
        unreadable.len(),
    );
    report("Checking storage and local model", 0, 1, 0);
    if photos == 0
        && let Some(error) = unavailable_error
    {
        return Err(error);
    }
    ensure!(
        photos > 0,
        "Selected archives contain no supported photos. Videos are skipped; choose the photo ZIP parts for a fresh run"
    );
    let available = available_bytes(&store.root)?;
    let required = largest.saturating_mul(2).saturating_add(1024 * 1024 * 1024);
    ensure!(
        available >= required,
        "Workspace needs at least {} MiB free for the largest photo, bounded cache and checkpoints; {} MiB available",
        required / (1024 * 1024),
        available / (1024 * 1024)
    );
    let _write_check =
        tempfile::NamedTempFile::new_in(&store.root).context("Workspace is not writable")?;
    if native.file_name().is_some_and(|v| v == "AtlasNative") {
        for name in ["sface.onnx", "yunet.onnx"] {
            ensure!(
                native
                    .parent()
                    .context("Missing worker directory")?
                    .join("FaceModels")
                    .join(name)
                    .is_file(),
                "Missing packaged face model: {name}"
            );
        }
    }
    let native = Worker::start(native, &[])?;
    let packaged_inference = inference.file_name().is_some_and(|v| v == "AtlasInference");
    let check_model = || -> Result<(String, Value)> {
        let mut inference = Worker::start(
            inference,
            &["--model".into(), model.to_string_lossy().into_owned()],
        )?;
        ensure!(
            inference.version == "atlas-guided-v3",
            "Unsupported local model worker protocol"
        );
        let check=inference.request(&json!({"measure":[{"id":"startup-check","prompt":"Return an empty object.","schema":"{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}","max_tokens":64}]}),60)?;
        ensure!(
            check["measurements"][0]["id"] == "startup-check"
                && check["measurements"][0]["input_tokens"]
                    .as_i64()
                    .is_some_and(|n| n > 0 && n <= 8192),
            "Local model/tokenizer preflight failed"
        );
        let image_check = if packaged_inference {
            probe_image(store, &mut inference)?
        } else {
            json!({"state":"not_requested","reason":"custom_worker"})
        };
        Ok((inference.version.clone(), image_check))
    };
    // A runtime that cannot initialize is not a recoverable per-source failure.
    // Leave the fresh preflight checkpoint unset so an explicit resume retries it.
    let (inference_protocol, image_check) = check_model().map_err(|error| {
        anyhow::anyhow!("Local model preflight failed before import: {error:#}")
    })?;
    report("Checking storage and local model", 1, 1, 0);
    Ok(
        json!({"elapsed_seconds":start.elapsed().as_secs_f64(),"photos":photos,"readable_archives":readable,"unreadable_archives":unreadable,"unsupported_file_types":unsupported,"skipped_unsupported_bytes":unsupported_bytes,"sampling_denominator":"supported unique photos after import","skipped_videos":videos,"skipped_video_bytes":skipped_bytes,"largest_photo_bytes":largest,"available_workspace_bytes":available,"required_workspace_bytes":required,"native_protocol":native.version,"offline_ocr_available":native.offline_ocr_available(),"inference_protocol":inference_protocol,"model_preflight":"passed","image_runtime_check":image_check,"video_payload_reads":0}),
    )
}
