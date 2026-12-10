use super::{Control, Limits};
use crate::maps::GeoBounds;
use anyhow::{Context, Result, bail, ensure};
use flate2::bufread::GzDecoder;
use std::{collections::BTreeMap, io::Read};

pub trait RangeRead {
    fn length(&self) -> u64;
    fn read(&mut self, offset: u64, length: usize, control: &Control) -> Result<Vec<u8>>;
}
#[derive(Clone, Debug)]
pub struct TileRef {
    pub id: u64,
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub offset: u64,
    pub length: usize,
}
#[derive(Clone, Debug)]
struct Entry {
    id: u64,
    run: u64,
    offset: u64,
    length: usize,
}
pub struct Archive<S> {
    pub source: S,
    pub metadata: serde_json::Value,
    pub compression: u8,
    root: Vec<Entry>,
    leaves: BTreeMap<(u64, usize), Vec<Entry>>,
    leaf_offset: u64,
    leaf_length: u64,
    tile_offset: u64,
    tile_length: u64,
    internal: u8,
    min_zoom: u8,
    max_zoom: u8,
}
pub fn inflate(bytes: &[u8], compression: u8, limit: usize) -> Result<Vec<u8>> {
    ensure!(bytes.len() <= limit, "Compressed map payload exceeds limit");
    match compression {
        1 => Ok(bytes.to_vec()),
        2 => {
            let mut output = Vec::new();
            let mut decoder = GzDecoder::new(std::io::Cursor::new(bytes));
            decoder
                .by_ref()
                .take(limit as u64 + 1)
                .read_to_end(&mut output)?;
            ensure!(output.len() <= limit, "Expanded map payload exceeds limit");
            ensure!(
                decoder.into_inner().position() == bytes.len() as u64,
                "Trailing gzip map payload bytes"
            );
            Ok(output)
        }
        _ => bail!("Unsupported PMTiles compression"),
    }
}
pub fn varint(bytes: &[u8], cursor: &mut usize) -> Result<u64> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.get(*cursor).context("Truncated map varint")?;
        *cursor += 1;
        ensure!(shift != 63 || byte <= 1, "Overflowing map varint");
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Ok(value);
        }
    }
    bail!("Overflowing map varint")
}
fn directory(bytes: &[u8], max_entries: usize) -> Result<Vec<Entry>> {
    let mut cursor = 0;
    let count = usize::try_from(varint(bytes, &mut cursor)?)?;
    ensure!(
        count > 0 && count <= max_entries,
        "Invalid PMTiles directory size"
    );
    let mut entries = Vec::with_capacity(count);
    let mut id = 0u64;
    for i in 0..count {
        let delta = varint(bytes, &mut cursor)?;
        ensure!(i == 0 || delta > 0, "Unordered PMTiles directory");
        id = id.checked_add(delta).context("PMTiles tile ID overflow")?;
        entries.push(Entry {
            id,
            run: 0,
            offset: 0,
            length: 0,
        });
    }
    for entry in &mut entries {
        entry.run = varint(bytes, &mut cursor)?;
    }
    for entry in &mut entries {
        entry.length = usize::try_from(varint(bytes, &mut cursor)?)?;
        ensure!(entry.length > 0, "Empty PMTiles entry");
    }
    for i in 0..count {
        let offset = varint(bytes, &mut cursor)?;
        entries[i].offset = if offset == 0 {
            ensure!(i > 0, "Invalid first PMTiles offset");
            entries[i - 1]
                .offset
                .checked_add(entries[i - 1].length as u64)
                .context("PMTiles offset overflow")?
        } else {
            offset - 1
        };
        if entries[i].run > 0 {
            let end = entries[i]
                .id
                .checked_add(entries[i].run)
                .context("PMTiles run overflow")?;
            ensure!(
                i + 1 == count || end <= entries[i + 1].id,
                "Overlapping PMTiles runs"
            );
        }
    }
    ensure!(cursor == bytes.len(), "Trailing PMTiles directory bytes");
    Ok(entries)
}
fn read_section<S: RangeRead>(
    source: &mut S,
    offset: u64,
    length: u64,
    cap: usize,
    control: &Control,
) -> Result<Vec<u8>> {
    ensure!(
        length <= cap as u64
            && offset >= 127
            && offset
                .checked_add(length)
                .is_some_and(|end| end <= source.length()),
        "Invalid PMTiles section bounds"
    );
    source.read(offset, usize::try_from(length)?, control)
}
impl<S: RangeRead> Archive<S> {
    pub fn open(mut source: S, limits: &Limits, control: &Control) -> Result<Self> {
        control.check()?;
        let header = source.read(0, 127, control)?;
        ensure!(
            header.len() == 127 && &header[..8] == b"PMTiles\x03",
            "Expected PMTiles v3"
        );
        let n = |at: usize| {
            u64::from_le_bytes(header[at..at + 8].try_into().expect("fixed header slice"))
        };
        let (root_offset, root_length) = (n(8), n(16));
        let (meta_offset, meta_length) = (n(24), n(32));
        let (leaf_offset, leaf_length, tile_offset, tile_length) = (n(40), n(48), n(56), n(64));
        ensure!(
            root_offset
                .checked_add(root_length)
                .is_some_and(|end| end <= 16384),
            "PMTiles root exceeds header window"
        );
        ensure!(
            header[99] == 1 && matches!(header[97], 1 | 2) && matches!(header[98], 1 | 2),
            "Only uncompressed/gzip MVT PMTiles are supported"
        );
        ensure!(
            header[100] <= header[101] && header[101] <= 26,
            "Unsupported PMTiles zooms"
        );
        for (offset, length) in [(leaf_offset, leaf_length), (tile_offset, tile_length)] {
            ensure!(
                offset >= 127
                    && offset
                        .checked_add(length)
                        .is_some_and(|end| end <= source.length()),
                "PMTiles data section outside archive"
            );
        }
        let mut sections = [
            (root_offset, root_length),
            (meta_offset, meta_length),
            (leaf_offset, leaf_length),
            (tile_offset, tile_length),
        ]
        .into_iter()
        .filter(|(_, length)| *length > 0)
        .collect::<Vec<_>>();
        sections.sort_unstable();
        for pair in sections.windows(2) {
            ensure!(
                pair[0]
                    .0
                    .checked_add(pair[0].1)
                    .is_some_and(|end| end <= pair[1].0),
                "Overlapping PMTiles sections"
            );
        }
        let root_bytes = read_section(&mut source, root_offset, root_length, 16384, control)?;
        let root = directory(
            &inflate(&root_bytes, header[97], limits.directory_bytes)?,
            limits.directory_entries,
        )?;
        let metadata = read_section(
            &mut source,
            meta_offset,
            meta_length,
            limits.metadata_bytes,
            control,
        )?;
        let metadata =
            serde_json::from_slice(&inflate(&metadata, header[97], limits.metadata_bytes)?)?;
        Ok(Self {
            source,
            metadata,
            compression: header[98],
            root,
            leaves: BTreeMap::new(),
            leaf_offset,
            leaf_length,
            tile_offset,
            tile_length,
            internal: header[97],
            min_zoom: header[100],
            max_zoom: header[101],
        })
    }
    fn entry(&mut self, id: u64, limits: &Limits, control: &Control) -> Result<Option<Entry>> {
        let mut key = None;
        for _ in 0..4 {
            control.check()?;
            let dir = key.as_ref().map(|k| &self.leaves[k]).unwrap_or(&self.root);
            let position = dir.partition_point(|e| e.id <= id);
            if position == 0 {
                return Ok(None);
            }
            let entry = dir[position - 1].clone();
            if entry.run > 0 {
                return Ok((id
                    < entry
                        .id
                        .checked_add(entry.run)
                        .context("Tile run overflow")?)
                .then_some(entry));
            }
            ensure!(
                entry.length <= limits.directory_bytes,
                "Compressed leaf exceeds bound"
            );
            ensure!(
                entry
                    .offset
                    .checked_add(entry.length as u64)
                    .is_some_and(|end| end <= self.leaf_length),
                "Leaf outside directory section"
            );
            let next = (entry.offset, entry.length);
            ensure!(Some(next) != key, "Cyclic PMTiles directory");
            if !self.leaves.contains_key(&next) {
                ensure!(
                    self.leaves.len() < limits.leaf_directories,
                    "PMTiles leaf count limit exceeded"
                );
                let bytes =
                    self.source
                        .read(self.leaf_offset + entry.offset, entry.length, control)?;
                let parsed = directory(
                    &inflate(&bytes, self.internal, limits.directory_bytes)?,
                    limits.directory_entries,
                )?;
                ensure!(
                    self.root.len()
                        + self.leaves.values().map(Vec::len).sum::<usize>()
                        + parsed.len()
                        <= limits.directory_entries,
                    "Cumulative PMTiles directory ceiling exceeded"
                );
                self.leaves.insert(next, parsed);
            }
            key = Some(next);
        }
        bail!("PMTiles directory depth exceeded")
    }
    pub fn plan(
        &mut self,
        bounds: GeoBounds,
        z: u8,
        limits: &Limits,
        control: &Control,
    ) -> Result<Vec<TileRef>> {
        bounds.validate()?;
        ensure!(
            bounds.west < bounds.east
                && bounds.south < bounds.north
                && bounds.south >= -85.0511287798066
                && bounds.north <= 85.0511287798066
                && z >= self.min_zoom
                && z <= self.max_zoom,
            "Unsupported regional PMTiles coverage"
        );
        let (left, right, top, bottom) = tile_bounds(bounds, z);
        let count = u64::from(right - left + 1) * u64::from(bottom - top + 1);
        ensure!(
            count <= limits.tiles as u64,
            "Regional tile ceiling exceeded"
        );
        let mut result = Vec::with_capacity(count as usize);
        for tx in left..=right {
            for ty in top..=bottom {
                let id = tile_id(z, tx, ty)?;
                let entry = self
                    .entry(id, limits, control)?
                    .context("Regional archive is missing a requested detailed tile")?;
                ensure!(
                    entry.length <= limits.tile_bytes
                        && entry
                            .offset
                            .checked_add(entry.length as u64)
                            .is_some_and(|end| end <= self.tile_length),
                    "Invalid tile data bounds"
                );
                result.push(TileRef {
                    id,
                    z,
                    x: tx,
                    y: ty,
                    offset: self.tile_offset + entry.offset,
                    length: entry.length,
                });
            }
        }
        result.sort_by_key(|tile| tile.id);
        Ok(result)
    }
}
/// Closed west/north, exclusive east/south. Inverse Mercator round-off at
/// fixed public grid edges is snapped only in tile-index space (1e-8 tile).
/// Source coordinates and map viewport precision are never quantized here.
fn tile_bounds(bounds: GeoBounds, z: u8) -> (u32, u32, u32, u32) {
    let n = 1u32 << z;
    let snap = |v: f64| {
        let r = v.round();
        if (v - r).abs() <= 1e-8 { r } else { v }
    };
    let x = |lon: f64| snap((lon + 180.) / 360. * f64::from(n));
    let y = |lat: f64| {
        snap((1. - lat.to_radians().tan().asinh() / std::f64::consts::PI) / 2. * f64::from(n))
    };
    let lower = |v: f64| (v.floor().max(0.) as u32).min(n - 1);
    let upper = |v: f64| ((v.ceil() - 1.).max(0.) as u32).min(n - 1);
    (
        lower(x(bounds.west)),
        upper(x(bounds.east)),
        lower(y(bounds.north)),
        upper(y(bounds.south)),
    )
}
pub fn tile_id(z: u8, mut x: u32, mut y: u32) -> Result<u64> {
    ensure!(
        z <= 26 && x < (1u32 << z) && y < (1u32 << z),
        "Invalid tile coordinate"
    );
    let mut distance = 0u64;
    let mut s = (1u32 << z) / 2;
    while s > 0 {
        let rx = u32::from(x & s != 0);
        let ry = u32::from(y & s != 0);
        distance += u64::from(s) * u64::from(s) * u64::from((3 * rx) ^ ry);
        if ry == 0 {
            if rx == 1 {
                x = (1u32 << z) - 1 - x;
                y = (1u32 << z) - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        s /= 2;
    }
    Ok(((1u64 << (2 * z)) - 1) / 3 + distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn public_grid_has_exact_exclusive_upper_tile_edges() {
        for (x, y, expected) in [
            (1024, 1024, 400),
            (1024, 0, 768),
            (1024, 2047, 768),
            (0, 1024, 360),
            (2047, 1024, 360),
        ] {
            let spec = super::super::grid_region(x, y).unwrap();
            let (l, r, t, b) = tile_bounds(spec.coverage, 15);
            assert_eq!((r - l + 1) * (b - t + 1), expected, "cell {x}/{y}");
        }
        let spec = super::super::grid_region(1024, 1).unwrap();
        let (l, r, t, b) = tile_bounds(spec.coverage, 15);
        assert_eq!((r - l + 1) * (b - t + 1), 1024);
    }

    #[test]
    fn hilbert_ids_match_pmtiles_reference_and_reject_overflow() {
        for (z, x, y, id) in [
            (0, 0, 0, 0),
            (1, 0, 0, 1),
            (1, 0, 1, 2),
            (1, 1, 1, 3),
            (1, 1, 0, 4),
            (2, 0, 0, 5),
            (2, 1, 0, 6),
            (2, 1, 1, 7),
            (2, 0, 1, 8),
        ] {
            assert_eq!(tile_id(z, x, y).unwrap(), id);
        }
        assert!(tile_id(27, 0, 0).is_err());
        assert!(tile_id(1, 2, 0).is_err());
    }
    #[test]
    fn directories_varints_and_expansion_are_bounded() {
        assert!(varint(&[0x80; 11], &mut 0).is_err());
        assert!(
            varint(
                &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 2],
                &mut 0
            )
            .is_err()
        );
        assert!(directory(&[1, 0, 1, 10, 0], 10).is_err()); // first offset cannot be elided
        assert!(directory(&[2, 0, 0], 10).is_err()); // duplicate IDs
        assert!(directory(&[11], 10).is_err());
        let entries = directory(&[1, 0, 1, 10, 1], 10).unwrap();
        assert_eq!(
            (
                entries[0].id,
                entries[0].run,
                entries[0].offset,
                entries[0].length
            ),
            (0, 1, 0, 10)
        );
        assert!(directory(&[1, 0, 1, 10, 1, 0], 10).is_err());
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&vec![0; 4096]).unwrap();
        let bytes = encoder.finish().unwrap();
        assert!(inflate(&bytes, 2, 1000).is_err());
        assert_eq!(inflate(&bytes, 2, 5000).unwrap().len(), 4096);
        let mut trailing = bytes;
        trailing.push(0);
        assert!(inflate(&trailing, 2, 5000).is_err());
        assert!(inflate(&[0; 8], 3, 100).is_err());
    }
}
