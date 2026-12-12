//! Publication policy hook. Under the guess-first policy nothing is withheld.
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub const VERSION: &str = "atlas-publication-policy-1";

/// Guess-first policy: descriptions that mention a time of day are published
/// like any other model reading. The audit shape is kept for saved readers.
pub fn apply(_observations: &mut BTreeMap<String, Value>) -> Value {
    json!({"version":VERSION,"withheld_visible":[],"scope":"No model descriptions are withheld. Readings are best guesses; original model responses remain local."})
}
