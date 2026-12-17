use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FORMAT: &str = "library-atlas/2";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvidenceValue {
    pub source: String,
    pub field: String,
    pub value: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metadata {
    pub values: Vec<EvidenceValue>,
    pub warnings: Vec<String>,
    pub extraction: String,
}

impl Metadata {
    pub fn add(&mut self, source: &str, field: &str, value: impl Into<Value>) {
        self.values.push(EvidenceValue {
            source: source.into(),
            field: field.into(),
            value: value.into(),
        });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Occurrence {
    pub archive: String,
    pub member: String,
    pub index: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub kind: String,
    pub copies: Vec<Occurrence>,
    pub metadata: Metadata,
    pub capture_day: Option<String>,
    pub capture_utc: Option<String>,
    pub date_conflict: bool,
    pub gps: Option<[f64; 2]>,
    pub gps_conflict: bool,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Coverage {
    pub archive_count: usize,
    pub entries: usize,
    pub directories: usize,
    pub media_occurrences: usize,
    pub sidecars: usize,
    pub other_entries: usize,
    pub failed_entries: usize,
    pub queued_entries: usize,
    pub unique_stills: usize,
    pub unique_videos: usize,
    pub duplicate_copies: usize,
    pub dated_assets: usize,
    pub gps_assets: usize,
    pub conflicting_dates: usize,
    pub conflicting_gps: usize,
    pub matched_sidecars: usize,
    pub ambiguous_sidecars: usize,
    pub unmatched_sidecars: usize,
    pub extraction_warnings: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_videos: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_video_sidecars: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_video_bytes: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_unsupported_entries: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_unsupported_bytes: usize,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub skipped_unsupported_types: std::collections::BTreeMap<String, usize>,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub format: String,
    pub run_id: String,
    pub snapshot: String,
    pub complete: bool,
    pub coverage: Coverage,
    pub assets: Vec<Asset>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub stage: String,
    pub completed: usize,
    pub total: usize,
    pub reused: usize,
    pub failed: usize,
    pub elapsed_seconds: f64,
}

impl Progress {
    pub(crate) fn step(
        stage: &str,
        completed: usize,
        total: usize,
        start: std::time::Instant,
    ) -> Self {
        Self {
            stage: stage.into(),
            completed,
            total,
            reused: 0,
            failed: 0,
            elapsed_seconds: start.elapsed().as_secs_f64(),
        }
    }
}

/// Progress writer for the command line: one JSON line per stage change,
/// failure change or finish, otherwise at most one every quarter second. Per
/// item lines made the log 80,000 lines long for one import.
pub fn progress_lines() -> impl FnMut(Progress) {
    let mut last: Option<(String, usize, std::time::Instant)> = None;
    move |p: Progress| {
        let now = std::time::Instant::now();
        let quiet = last.as_ref().is_some_and(|(stage, failed, at)| {
            *stage == p.stage
                && *failed == p.failed
                && p.completed < p.total
                && now.duration_since(*at) < std::time::Duration::from_millis(250)
        });
        if !quiet {
            if let Ok(line) = serde_json::to_string(&p) {
                eprintln!("{line}");
            }
            last = Some((p.stage.clone(), p.failed, now));
        }
    }
}

pub fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

pub fn kind(path: &str) -> &'static str {
    if path.ends_with('/') {
        return "directory";
    }
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "tif" | "tiff" | "webp" | "gif" | "bmp" => {
            "still"
        }
        "mov" | "mp4" | "m4v" | "avi" | "mkv" | "3gp" => "video",
        "json" => "sidecar",
        _ => "other",
    }
}
