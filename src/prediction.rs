//! Typed dossier contracts, separate from the legacy claim/evidence sanitizer.
pub mod animal_domain;
pub mod circles;
pub mod comparison;
pub mod discovery;
pub mod domains;
pub mod enrichment;
pub mod evaluation;
pub mod geographic;
pub mod index;
pub mod jobs;
pub mod narrative;
mod numeric;
pub mod pair_scene;
pub mod persistence;
pub mod photo_dates;
pub mod policy;
pub mod publication;
pub mod relationship_scene;
pub mod relationships;
mod roots;
pub mod routine;
pub mod runtime;
pub mod scope;
pub mod segments;
pub mod types;
use anyhow::Result;
use serde::Serialize;
pub use types::*;
pub const SCHEMA_VERSION: &str = "predictive-dossier-v1";

/// JSON objects are key-ordered. Typed unordered collections use BTreeSet;
/// arrays such as directed subjects and ranking deliberately retain order.
pub fn fingerprint(value: &impl Serialize) -> Result<String> {
    // Retain the original conversion (including map ordering and custom
    // Serialize behavior), then normalize numeric spellings without repeatedly
    // allocating and parsing the complete evidence tree.
    numeric::fingerprint(serde_json::to_value(value)?)
}
