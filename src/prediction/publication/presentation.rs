//! Explicit desktop transport over a fully verified immutable publication.
//! Omitted evidence/metadata remain in the saved publication and source APIs.
use super::{DossierSnapshot, Manifest, Publication, SummarySentence, load};
use crate::{
    maps::MapCard,
    prediction::{
        DossierEntity, EntityLineage, Prediction, ProviderState, SubjectRef,
        animal_domain::AnimalCard,
    },
    store::Store,
};
use anyhow::Result;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

const VERSION: &str = "dossier-presentation-v1";

#[derive(Serialize)]
struct Presentation<'a> {
    presentation_version: &'static str,
    manifest: PresentedManifest<'a>,
    dossier: PresentedSnapshot<'a>,
    reader: &'a str,
}

#[derive(Serialize)]
struct PresentedManifest<'a> {
    schema_version: &'a str,
    publication_id: &'a str,
    basis_hash: &'a str,
    reader_file: &'a str,
    snapshot_file: &'a str,
}
impl<'a> From<&'a Manifest> for PresentedManifest<'a> {
    fn from(saved: &'a Manifest) -> Self {
        Self {
            schema_version: &saved.schema_version,
            publication_id: &saved.publication_id,
            basis_hash: &saved.basis_hash,
            reader_file: &saved.reader_file,
            snapshot_file: &saved.snapshot_file,
        }
    }
}

#[derive(Serialize)]
struct PresentedSnapshot<'a> {
    schema_version: &'a str,
    basis_hash: &'a str,
    entities: &'a [DossierEntity],
    predictions: &'a [Prediction],
    summary: &'a [SummarySentence],
    providers: &'a BTreeMap<String, ProviderState>,
    identity_lineage: &'a [EntityLineage],
    maps: &'a [MapCard],
    animals: &'a [AnimalCard],
    geography: PresentedGeography<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a crate::prediction::scope::DossierScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    narrative: Option<&'a crate::prediction::narrative::Narrative>,
}
#[derive(Serialize)]
struct PresentedGeography<'a> {
    sites: Vec<PresentedSite<'a>>,
}
#[derive(Serialize)]
struct PresentedSite<'a> {
    subject: &'a SubjectRef,
    display_label: &'a str,
    source_ids: &'a BTreeSet<String>,
}
impl<'a> From<&'a DossierSnapshot> for PresentedSnapshot<'a> {
    fn from(saved: &'a DossierSnapshot) -> Self {
        Self {
            schema_version: &saved.schema_version,
            basis_hash: &saved.basis_hash,
            entities: &saved.entities,
            predictions: &saved.predictions,
            summary: &saved.summary,
            providers: &saved.providers,
            identity_lineage: &saved.identity_lineage,
            maps: &saved.maps,
            animals: &saved.animals,
            scope: saved.scope.as_ref(),
            narrative: saved.narrative.as_ref(),
            geography: PresentedGeography {
                sites: saved
                    .geography
                    .sites
                    .iter()
                    .map(|site| PresentedSite {
                        subject: &site.subject,
                        display_label: &site.display_label,
                        source_ids: &site.source_ids,
                    })
                    .collect(),
            },
        }
    }
}
impl<'a> From<&'a Publication> for Presentation<'a> {
    fn from(saved: &'a Publication) -> Self {
        Self {
            presentation_version: VERSION,
            manifest: (&saved.manifest).into(),
            dossier: (&saved.dossier).into(),
            reader: &saved.reader,
        }
    }
}

/// Validate the complete publication/artifact set before writing anything.
/// Borrowed serialization avoids constructing another full JSON tree or body.
/// The basis hash describes the original full snapshot, not this presentation.
pub fn write_presentation(
    store: &Store,
    publication_id: Option<&str>,
    output: impl Write,
) -> Result<()> {
    let saved = load(store, publication_id)?;
    serde_json::to_writer(output, &Presentation::from(&saved))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::prediction::fingerprint;
    use serde_json::{Value, json};

    fn parity(bytes: &[u8]) {
        let old = (|| -> anyhow::Result<String> {
            fingerprint(&serde_json::from_slice::<Value>(bytes)?)
        })()
        .map_err(|e| e.to_string());
        let owned = super::super::snapshot_fingerprint(bytes).map_err(|e| e.to_string());
        assert_eq!(owned, old);
    }

    #[test]
    fn owned_snapshot_fingerprint_preserves_hashes_and_parser_errors() {
        let mut value = json!({"cycle":5.904_683_541_031_949e-251,
            "tail":-8.084_917_856_989_876e-44,"types":[i64::MIN,u64::MAX,-0.0,0.0,1,1.0],
            "text":"\u{0000}\n\\\"हिन्दी 🐈","objects":{"z":[],"a":{}}});
        for _ in 0..40 {
            let bytes = serde_json::to_vec(&value).unwrap();
            parity(&bytes);
            value = serde_json::from_slice(&bytes).unwrap();
        }
        for depth in [0, 1, 126, 127, 128, 129] {
            for leaf in ["null", "[]", "{}"] {
                parity(format!("{}{}{}", "[".repeat(depth), leaf, "]".repeat(depth)).as_bytes());
            }
        }
        for bytes in [b"{bad".as_slice(), b"[1e999]", b"1 2", b"{\"x\":null"] {
            parity(bytes);
        }
    }
}
