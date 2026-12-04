use library_atlas::{
    store::Store,
    workflow::pipeline::{self, Options},
};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

// These fictional runs exercise post-review recovery. The dedicated review test
// calls the real controller directly to verify that it waits for confirmation.
pub fn run_confirming_fixture_review(
    store: &mut Store,
    options: Options<'_>,
    mut progress: impl FnMut(library_atlas::model::Progress),
) -> anyhow::Result<serde_json::Value> {
    let result = pipeline::run(store, options, false, &mut progress)?;
    if result["plan"]["state"] == "awaiting_face_review" {
        let resume = Options {
            archives: &[],
            ..options
        };
        pipeline::run(store, resume, true, progress)
    } else {
        Ok(result)
    }
}

pub fn fixture(
    root: &Path,
    names: impl IntoIterator<Item = String>,
    worker_script: &str,
) -> (PathBuf, PathBuf, PathBuf) {
    let archive = root.join("input.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for (i, name) in names.into_iter().enumerate() {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!("fictional image {i}").as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
    let worker = root.join("worker.py");
    fs::write(&worker, worker_script).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let model = root.join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    fs::write(model.join("weights.safetensors"), "fixture").unwrap();
    (archive, worker, model)
}
