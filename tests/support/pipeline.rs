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
    assets: &Path,
    mut progress: impl FnMut(library_atlas::model::Progress),
) -> anyhow::Result<serde_json::Value> {
    let result = pipeline::run(store, options, false, Some(assets), &mut progress)?;
    if result["plan"]["state"] == "awaiting_face_review" {
        let resume = Options {
            archives: &[],
            ..options
        };
        mark_owner(store);
        pipeline::run(store, resume, true, None, progress)
    } else {
        Ok(result)
    }
}

/// Continue needs exactly one person marked "This is me" when the review
/// shows anyone: mark the largest group unless the test already chose someone.
pub fn mark_owner(store: &Store) {
    let people = library_atlas::scouting::people(store).unwrap();
    if people.iter().any(|p| p.owner) {
        return;
    }
    // With no people found there is no one to mark, and Continue allows that.
    let Some(person) = people.first() else {
        return;
    };
    library_atlas::scouting::feedback(store, "owner", serde_json::json!({"person":person.id}))
        .unwrap();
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
    let (shebang, body) = worker_script.split_once('\n').unwrap();
    fs::write(&worker, format!("{shebang}\n{NATIVE_V4_PRELUDE}{body}")).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let model = root.join("model");
    fs::create_dir(&model).unwrap();
    fs::write(model.join("config.json"), "{}").unwrap();
    fs::write(model.join("weights.safetensors"), "fixture").unwrap();
    (archive, worker, model)
}

/// Prepared shared analysis assets for a fresh run: one fictional map pack and a
/// fictional animal model. Fixture photos carry no GPS, so regional preparation is
/// a no-op, and the native prelude reports no animals.
pub fn analysis_assets(root: &Path) -> PathBuf {
    let installed = root.join("analysis-assets");
    let manifest = animal_model(&root.join("animal-model-source"));
    let status = library_atlas::analysis_assets::install(
        &installed,
        Some(&manifest),
        Some(&manifest.with_file_name("policy.json")),
        &[map_pack(&root.join("map-pack-source"))],
    )
    .unwrap();
    assert_eq!(status["ready"], true, "{status}");
    installed
}

/// A fictional, non-renderable map pack accepted by the shared asset installer.
pub fn map_pack(root: &Path) -> PathBuf {
    use library_atlas::{maps::*, model::digest};
    use std::collections::BTreeMap;
    fs::create_dir_all(root).unwrap();
    let feature = MapFeature {
        id: "fictional-park".into(),
        kind: FeatureKind::Park,
        names: BTreeMap::from([("name:en".into(), "Fictional park".into())]),
        geometry: Geometry::Point([8., 42.]),
    };
    fs::write(
        root.join("features.jsonl"),
        serde_json::to_string(&feature).unwrap() + "\n",
    )
    .unwrap();
    fs::write(
        root.join("style.json"),
        include_str!("../../contracts/map-pack-v1.style.json"),
    )
    .unwrap();
    fs::write(root.join("font.ttf"), "fictional-font-not-renderable").unwrap();
    fs::write(root.join("LICENSE.txt"), "fictional test resources").unwrap();
    let files = [
        ("features.jsonl", "features"),
        ("style.json", "style"),
        ("font.ttf", "font"),
        ("LICENSE.txt", "license"),
    ]
    .into_iter()
    .map(|(path, role)| PackFile {
        path: path.into(),
        role: role.into(),
        sha256: sha256_file(&root.join(path)).unwrap(),
        bytes: fs::metadata(root.join(path)).unwrap().len(),
    })
    .collect();
    let manifest = PackManifest {
        schema_version: PACK_SCHEMA.into(),
        pack_id: "fictional-region".into(),
        revision: "fixture-v1".into(),
        producer: "test".into(),
        coverage: GeoBounds {
            west: 7.,
            south: 41.,
            east: 9.,
            north: 43.,
        },
        feature_coverage: BTreeMap::from([("park".into(), "fictional".into())]),
        sources: vec![PackSource {
            url: "fictional:no-network".into(),
            release: "fixture".into(),
            sha256: digest(b"fixture"),
            license: "fixture-only".into(),
            attribution: "Fictional fixture".into(),
        }],
        files,
        font_postscript_name: "FixtureFont".into(),
    };
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    root.into()
}

/// A fictional animal model manifest with an authored acceptance policy beside it.
fn animal_model(root: &Path) -> PathBuf {
    use library_atlas::{analysis_assets as assets, animals::provider, model::digest};
    fs::create_dir_all(root.join("animal.mlpackage")).unwrap();
    let weights = "fictional animal weights";
    fs::write(root.join("animal.mlpackage/weights.bin"), weights).unwrap();
    let manifest = provider::Manifest {
        version: provider::VERSION.into(),
        model_id: "fictional-animal".into(),
        revision: "a".repeat(40),
        source_weight_sha256: digest(weights.as_bytes()),
        license: "fixture-only".into(),
        crop: provider::Crop::Body,
        preprocessing: "rgb-224-scale-fill-imagenet-model-normalization-1".into(),
        dimensions: 2,
        input_name: "image".into(),
        output_name: "embedding".into(),
        package: "animal.mlpackage".into(),
        files: vec![provider::ModelFile {
            path: "animal.mlpackage/weights.bin".into(),
            sha256: digest(weights.as_bytes()),
            bytes: weights.len() as u64,
        }],
    };
    let path = root.join("manifest.json");
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    let generation = digest(&fs::read(&path).unwrap());
    let mut policy = assets::provisional_policy(assets::SUPPORTED_ANIMAL_GENERATION, 2).unwrap();
    policy.generation = generation.clone();
    policy.acceptance.generation = generation;
    policy.acceptance.development_manifest = "fictional-authored-policy".into();
    policy.acceptance.decision_fingerprint = policy.decision_fingerprint().unwrap();
    fs::write(
        root.join("policy.json"),
        serde_json::to_vec(&policy).unwrap(),
    )
    .unwrap();
    path
}

/// Lets the single-request fixture scripts act as the production native worker:
/// started without `--model`, the script announces the multistage protocol and
/// each `scout-multistage` request is answered by replaying one legacy `scout`
/// request per face/OCR stage. Animal stages always find no animals.
const NATIVE_V4_PRELUDE: &str = r#"import builtins as _b, json as _j, sys as _s
_NATIVE='--model' not in _s.argv
_real_print=_b.print
_real_in=_s.stdin
class _Multistage:
 def __init__(self):self.pending=None;self.current=None
 def __iter__(self):return self
 def __next__(self):
  while True:
   if self.pending is not None:
    request,stages,out=self.pending
    if stages:
     stage=stages.pop(0)
     if stage=='animals':
      out[stage]={'status':'complete','schema_version':'animal-detections-1','payload':{'animals':[],'detector_version':'fixture-no-animals'}};continue
     self.current=stage
     return _j.dumps({'operation':'scout','path':request['path'],'faces':stage=='faces','ocr':stage=='ocr'})+'\n'
    self.pending=None
    _real_print(_j.dumps({'protocol':request['protocol'],'source_hash':request['source_hash'],'orientation_policy':'exif-once','coordinate_space':'normalized-oriented-top-left','width':100,'height':100,'stages':out}),flush=True)
   line=_real_in.readline()
   if not line:raise StopIteration
   try:request=_j.loads(line)
   except ValueError:return line
   if _NATIVE and isinstance(request,dict) and request.get('operation')=='scout-multistage':
    self.pending=(request,list(request['stages']),{});continue
   return line
_multistage=_Multistage()
def _shows_person(request):
 try:return int(open(request['path']).read().split()[-1]) in (1,3)
 except Exception:return True
def _print(*args,**kwargs):
 if args and isinstance(args[0],str):
  try:body=_j.loads(args[0])
  except ValueError:body=None
  if isinstance(body,dict):
   if _NATIVE and set(body)=={'ready'}:
    return _real_print(_j.dumps({'ready':'atlas-native-v4'}),**kwargs)
   if _multistage.current is not None:
    stage=_multistage.current;_multistage.current=None
    if 'error' in body:_multistage.pending[2][stage]={'status':'failed','error':body['error'],**({'error_domain':body['error_domain']} if 'error_domain' in body else {})}
    else:
     found=body.get(stage,[])
     # A few fixture images show one fictional person, so the review has someone
     # to mark "This is me" without that person's photos filling the sample.
     if stage=='faces' and not found and _shows_person(_multistage.pending[0]):found=[{'box':[0.4,0.1,0.2,0.3],'embedding':[1.0]+[0.0]*127,'thumbnail':'','detection_confidence':1.0}]
     _multistage.pending[2][stage]={'status':'complete','schema_version':stage+'-1','payload':{stage:found}}
    return
 return _real_print(*args,**kwargs)
_b.print=_print
_s.stdin=_multistage
"#;
