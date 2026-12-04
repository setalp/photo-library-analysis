use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};
fn collect(path: &Path, files: &mut Vec<String>) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(&path, files);
        } else {
            files.push(path.to_string_lossy().into_owned());
        }
    }
}
fn main() {
    let mut files = vec![
        "Cargo.toml".into(),
        "Cargo.lock".into(),
        "build.rs".into(),
        "data/places.zip".into(),
    ];
    for dir in ["src", "contracts"] {
        println!("cargo:rerun-if-changed={dir}");
        collect(Path::new(dir), &mut files);
    }
    files.sort();
    let mut hashes = BTreeMap::new();
    let mut digest = Sha256::new();
    for file in files {
        println!("cargo:rerun-if-changed={file}");
        let hash = format!("{:x}", Sha256::digest(fs::read(&file).unwrap()));
        digest.update(file.as_bytes());
        digest.update([0]);
        digest.update(hash.as_bytes());
        digest.update([0]);
        hashes.insert(file, hash);
    }
    let manifest = serde_json::json!({"version":"atlas-engine-build-1","source_digest":format!("{digest:x}",digest=digest.finalize()),"files":hashes});
    fs::write(
        Path::new(&std::env::var("OUT_DIR").unwrap()).join("engine-build.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}
