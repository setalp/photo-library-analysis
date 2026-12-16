//! Literal document facts from saved OCR. Document subjects and face identities
//! are separate entities; a name match never establishes document ownership.
pub mod document_policy;
pub mod extraction;
mod facts;
mod literal_documents;
pub(crate) mod occasions;
mod types;
pub mod world_labels;

use crate::{model::digest, store::Store};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub use facts::{document_facts, literal_kind};
pub use types::Fact;

fn id(prefix: &str, value: impl Serialize) -> String {
    format!(
        "{prefix}-{}",
        &digest(&serde_json::to_vec(&value).unwrap())[..24]
    )
}
