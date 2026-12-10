//! Offline, publication-addressed maps. Map ledgers are never analytical inputs.
pub mod cli;
mod geometry;
mod packs;
mod queue;
pub mod regional;

pub use geometry::*;
pub use packs::*;
pub(crate) use queue::saved_renderer_pin;
#[cfg(test)]
pub(crate) use queue::test_render_input_key;
pub use queue::*;

pub const PACK_SCHEMA: &str = "atlas-map-pack-v1";
pub const RENDERER_VERSION: &str = "atlas-map-coregraphics-v1";
pub const VIEWPORT_POLICY: &str = "viewport-policy-v1";
pub const MAP_POLICY: &str = "map-preparation-v1";
pub const LOGICAL_WIDTH: u32 = 360;
pub const LOGICAL_HEIGHT: u32 = 224;

/// Descriptor-only catalog for bounded preparation. Verify selected immutable
/// files before querying them; unrelated packs must not consume lookup budgets.
pub(crate) fn prepared_catalog(root: &std::path::Path) -> anyhow::Result<Vec<InstalledPack>> {
    packs::map_catalog(root)
}
pub(crate) fn verify_pack_until(
    pack: &InstalledPack,
    deadline: std::time::Instant,
) -> anyhow::Result<InstalledPack> {
    packs::open_pack_until(&pack.directory, Some(deadline), None)
}

pub(crate) fn verify_pack_bounded(
    pack: &InstalledPack,
    deadline: std::time::Instant,
    cancelled: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<InstalledPack> {
    packs::open_pack_until(&pack.directory, Some(deadline), Some(cancelled))
}

/// Isolate new map fingerprints from the legacy JSON parser's f64 rounding.
/// Retain full precision: iterate serialization to a fixed point, never quantize
/// coordinates. Changing serde_json globally could reinterpret legacy run hashes.
pub(crate) fn stable_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    mut value: T,
) -> anyhow::Result<T> {
    let mut previous = serde_json::to_vec(&value)?;
    for _ in 0..8 {
        value = serde_json::from_slice(&previous)?;
        let next = serde_json::to_vec(&value)?;
        if next == previous {
            return Ok(value);
        }
        previous = next;
    }
    anyhow::bail!("Map JSON numbers did not reach a stable persistence representation")
}
