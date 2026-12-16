//! Source-backed physical sites and versioned local-provider mappings. Pure
//! analytical reconstruction reads saved mappings; preparation owns all writes.
use super::{index::EvidenceIndex, *};
use crate::maps::FeatureKind;
use crate::{
    evidence_units,
    maps::{
        self, Coordinate, Geometry, MapCard, MapRenderer, MapTarget, PlaceQuery, PlaceResolution,
        SpatialExtent,
    },
    model::{Asset, Inventory},
    store::Store,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

pub const VERSION: &str = "physical-sites-v1";
pub(crate) const CURRENT: &str = "geographic_projection_current";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinateObservation {
    pub source_id: String,
    pub coordinate: Coordinate,
    pub measured_accuracy_m: Option<f64>,
    pub source_agreement_m: Option<f64>,
    pub coordinate_sources: Vec<crate::model::EvidenceValue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeographicSite {
    pub subject: SubjectRef,
    pub source_ids: BTreeSet<String>,
    pub observations: Vec<CoordinateObservation>,
    pub extent: SpatialExtent,
    pub source_name: Option<String>,
    pub input_hash: String,
    pub mapping_revision: String,
    pub pack_set_hash: Option<String>,
    pub resolution: PlaceResolution,
    pub resolved_geometry: Option<Geometry>,
    pub display_label: String,
    pub source_evidence_ids: BTreeSet<String>,
    pub predecessor_mappings: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeographicProjection {
    pub schema_version: String,
    pub revision: String,
    pub sites: Vec<GeographicSite>,
    pub lineage: Vec<EntityLineage>,
    pub lookup_deferred: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapPlan {
    pub queue_id: String,
    pub geography_revision: String,
    pub target_fingerprint: String,
    pub input_revision: String,
    pub target_count: usize,
    pub lookup_deferred: usize,
}

fn inventory(index: &EvidenceIndex) -> Inventory {
    inventory_from(index.sources.values().cloned().collect())
}
fn inventory_from(assets: Vec<Asset>) -> Inventory {
    Inventory {
        format: crate::model::FORMAT.into(),
        run_id: String::new(),
        snapshot: String::new(),
        complete: true,
        coverage: Default::default(),
        assets,
        issues: vec![],
    }
}
fn current(store: &Store) -> Result<Option<GeographicProjection>> {
    let value: Option<GeographicProjection> = store.get_json(CURRENT)?;
    if let Some(v) = &value {
        ensure!(
            v.schema_version == VERSION && v.revision == projection_revision(v)?,
            "Invalid saved geographic mapping revision"
        );
    }
    Ok(value)
}
fn projection_revision(v: &GeographicProjection) -> Result<String> {
    fingerprint(&(&v.schema_version, &v.sites, &v.lineage, v.lookup_deferred))
}

fn equivalent_saved_projection(
    existing: &str,
    proposed: &GeographicProjection,
) -> Result<GeographicProjection> {
    let saved: GeographicProjection = serde_json::from_str(existing)?;
    ensure!(
        saved.schema_version == VERSION
            && saved.revision == proposed.revision
            && saved.revision == projection_revision(&saved)?,
        "Invalid immutable geographic mapping revision"
    );
    let saved_fingerprint = fingerprint(&saved)?;
    ensure!(
        saved_fingerprint == fingerprint(proposed)?,
        "Immutable geographic mapping collision"
    );
    // Typed decoding must not discard an unknown nested field or fill a missing
    // field and thereby conceal a different saved body. Only the established
    // numeric canonicalization may make different JSON spellings equivalent.
    let raw: serde_json::Value = serde_json::from_str(existing)?;
    ensure!(
        fingerprint(&raw)? == saved_fingerprint,
        "Immutable geographic mapping contains unrepresented fields"
    );
    Ok(saved)
}
fn unavailable(reason: &str) -> PlaceResolution {
    PlaceResolution {
        schema_version: maps::PLACE_RESOLUTION_VERSION.into(),
        lookup_complete: false,
        precision: "unresolved".into(),
        selected: None,
        candidates: vec![],
        coverage: "unavailable".into(),
        reason: reason.into(),
    }
}
fn coordinate(asset: &Asset) -> Option<Coordinate> {
    let [latitude_deg, longitude_deg] = asset
        .gps
        .filter(|_| !asset.gps_conflict && asset.origin != "possible_screenshot")?;
    let p = Coordinate {
        latitude_deg,
        longitude_deg,
    };
    p.validate().ok()?;
    Some(p)
}
fn observation(asset: &Asset) -> Option<CoordinateObservation> {
    let coordinate = coordinate(asset)?;
    // Only explicit meter-valued accuracy fields count; resolution radius and
    // agreement of source readings are never substituted for measured accuracy.
    let measured_accuracy_m = asset
        .metadata
        .values
        .iter()
        .filter(|v| {
            matches!(
                v.field.as_str(),
                "gps_accuracy_m" | "horizontal_accuracy_m" | "GPSHPositioningError"
            )
        })
        .filter_map(|v| v.value.as_f64())
        .filter(|v| v.is_finite() && *v >= 0.)
        .max_by(f64::total_cmp);
    let source_agreement_m = asset
        .metadata
        .values
        .iter()
        .filter(|v| v.field == "gps_resolution")
        .filter_map(|v| v.value["diameter_km"].as_f64())
        .filter(|v| v.is_finite() && *v >= 0.)
        .max_by(f64::total_cmp)
        .map(|v| v * 1000.);
    Some(CoordinateObservation {
        source_id: asset.id.clone(),
        coordinate,
        measured_accuracy_m,
        source_agreement_m,
        coordinate_sources: asset
            .metadata
            .values
            .iter()
            .filter(|v| {
                matches!(
                    v.field.as_str(),
                    "gps"
                        | "geoData"
                        | "geoDataExif"
                        | "gps_resolution"
                        | "gps_accuracy_m"
                        | "horizontal_accuracy_m"
                        | "GPSHPositioningError"
                )
            })
            .cloned()
            .collect(),
    })
}
/// Moves the photo nearest the coordinate-wise median to the front, so the
/// pin sits in the middle of the spot rather than on whichever photo has the
/// lowest ID. The median ignores a few stray fixes.
fn central_first(rows: &mut [CoordinateObservation]) {
    if rows.len() < 3 {
        return;
    }
    let median = |value: fn(&CoordinateObservation) -> f64| {
        let mut values: Vec<f64> = rows.iter().map(value).collect();
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    let center = [
        median(|r| r.coordinate.latitude_deg),
        median(|r| r.coordinate.longitude_deg),
    ];
    let distance = |r: &CoordinateObservation| {
        crate::geography::distance_km(
            center,
            [r.coordinate.latitude_deg, r.coordinate.longitude_deg],
        )
    };
    if let Some(best) = (0..rows.len()).min_by(|a, b| {
        distance(&rows[*a])
            .total_cmp(&distance(&rows[*b]))
            .then(rows[*a].source_id.cmp(&rows[*b].source_id))
    }) {
        rows[..=best].rotate_right(1);
    }
}

fn extent(rows: &[CoordinateObservation]) -> SpatialExtent {
    let Some(anchor) = rows.first().map(|o| o.coordinate) else {
        return SpatialExtent::default();
    };
    let capture_spread_m = rows
        .iter()
        .map(|r| {
            crate::geography::distance_km(
                [anchor.latitude_deg, anchor.longitude_deg],
                [r.coordinate.latitude_deg, r.coordinate.longitude_deg],
            ) * 1000.
        })
        .chain(rows.iter().filter_map(|r| r.source_agreement_m))
        .max_by(f64::total_cmp);
    SpatialExtent {
        coordinate: Some(anchor),
        // Observed coordinates define spread, not a surveyed parcel polygon.
        geometry: vec![],
        framing_only: false,
        measured_accuracy_m: if rows.iter().all(|r| r.measured_accuracy_m.is_some()) {
            rows.iter()
                .filter_map(|r| r.measured_accuracy_m)
                .max_by(f64::total_cmp)
        } else {
            None
        },
        capture_spread_m,
        inferred_extent_m: None,
    }
}

/// Pure projection, safe inside the publication semantic-basis recheck. Provider
/// lookup and map ledgers are deliberately excluded from this function.
pub fn augment(store: &Store, index: &mut EvidenceIndex) -> Result<GeographicProjection> {
    let prior = current(store)?;
    let units = evidence_units::build(&inventory(index));
    // Eligibility precedes spatial clustering: an unrelated source must not
    // choose an anchor, join two owner sites, or enlarge the owner's extent.
    // Keep full evidence units separately so historical episode IDs stay stable.
    let scoped_units = index.scope.as_ref().map(|_| {
        evidence_units::build(&inventory_from(
            index
                .sources
                .values()
                .filter(|asset| scope::owner_source(index, &asset.id))
                .cloned()
                .collect(),
        ))
    });
    let mut groups: Vec<BTreeSet<String>> = scoped_units
        .as_ref()
        .unwrap_or(&units)
        .places
        .iter()
        .map(|p| {
            p.source_ids
                .iter()
                .filter(|s| coordinate(&index.sources[*s]).is_some())
                .cloned()
                .collect()
        })
        .filter(|s: &BTreeSet<String>| !s.is_empty())
        .collect();
    let covered: BTreeSet<_> = groups.iter().flatten().cloned().collect();
    // GPS without a valid date remains spatial evidence; it cannot establish a
    // dated attendance period. Keep it instead of silently dropping the place.
    for asset in index.sources.values().filter(|a| {
        !covered.contains(&a.id) && coordinate(a).is_some() && scope::owner_source(index, &a.id)
    }) {
        groups.push(BTreeSet::from([asset.id.clone()]));
    }
    groups.sort();
    let mut source_groups = BTreeMap::<&str, Vec<usize>>::new();
    for (i, group) in groups.iter().enumerate() {
        for source in group {
            source_groups.entry(source).or_default().push(i);
        }
    }
    let prior_by_id: BTreeMap<_, _> = prior
        .iter()
        .flat_map(|p| &p.sites)
        .map(|s| (s.subject.id.as_str(), s))
        .collect();
    let mut inherited = BTreeMap::<usize, Vec<&GeographicSite>>::new();
    let mut overlaps = BTreeMap::<usize, Vec<&GeographicSite>>::new();
    // Home and workplace sites keep their own IDs below: a photo group that
    // shares photos with one must not take its ID (it would replace the
    // routine site and lose its recurrence rows).
    for old in prior
        .iter()
        .flat_map(|p| &p.sites)
        .filter(|s| !s.observations.is_empty() && !routine_site(s))
    {
        let mut hit_counts = BTreeMap::<usize, usize>::new();
        for source in &old.source_ids {
            for i in source_groups.get(source.as_str()).into_iter().flatten() {
                *hit_counts.entry(*i).or_default() += 1;
            }
        }
        let hits: Vec<_> = hit_counts.into_iter().map(|(i, n)| (n, i)).collect();
        for (_, i) in &hits {
            overlaps.entry(*i).or_default().push(old);
        }
        if let Some((_, i)) = hits
            .into_iter()
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
        {
            inherited.entry(i).or_default().push(old);
        }
    }
    let mut out = GeographicProjection {
        schema_version: VERSION.into(),
        revision: String::new(),
        sites: vec![],
        lineage: prior
            .as_ref()
            .map(|p| p.lineage.clone())
            .unwrap_or_default(),
        lookup_deferred: 0,
    };
    let mut named_fields = BTreeMap::<&str, Vec<&EvidenceRecord>>::new();
    for row in index.evidence.values() {
        if let EvidenceFeature::LiteralField { field, subject, .. } = &row.feature
            && subject.kind == SubjectKind::Place
            && matches!(
                field.as_str(),
                "venue_name" | "place_name" | "location_name"
            )
            && row.binding == BindingReliability::SourceBound
        {
            named_fields.entry(&subject.id).or_default().push(row);
        }
    }
    for (i, sources) in groups.into_iter().enumerate() {
        let inherited_id = inherited
            .get(&i)
            .and_then(|g| g.iter().map(|s| &s.subject.id).min())
            .cloned();
        let id = if let Some(id) = inherited_id {
            id
        } else {
            let predecessors: Vec<_> = overlaps
                .get(&i)
                .into_iter()
                .flatten()
                .map(|p| &p.subject.id)
                .collect();
            format!(
                "physical-site-{}",
                if predecessors.is_empty() {
                    fingerprint(&(VERSION, sources.first()))?
                } else {
                    fingerprint(&(VERSION, &sources, predecessors))?
                }
            )
        };
        let subject = SubjectRef {
            kind: SubjectKind::Place,
            id,
            generation: VERSION.into(),
            membership_revision: None,
        };
        let observations: Vec<_> = sources
            .iter()
            .filter_map(|s| observation(&index.sources[s]))
            .collect();
        let extent = extent(&observations);
        let source_names: BTreeSet<_> = named_fields
            .get(subject.id.as_str())
            .into_iter()
            .flatten()
            .filter(|e| e.root_sources.iter().any(|s| sources.contains(s)))
            .filter_map(|e| match &e.feature {
                EvidenceFeature::LiteralField {
                    field,
                    literal,
                    subject: named_site,
                    ..
                } if matches!(
                    field.as_str(),
                    "venue_name" | "place_name" | "location_name"
                ) && e.binding == BindingReliability::SourceBound
                    && named_site.semantic_key() == subject.semantic_key() =>
                {
                    Some(literal.clone())
                }
                _ => None,
            })
            .collect();
        let name = if source_names.len() == 1 {
            source_names.into_iter().next()
        } else {
            None
        };
        let mut site = make_site(
            subject,
            sources,
            observations,
            extent,
            name,
            BTreeSet::new(),
        )?;
        if let Some(old) = prior_by_id.get(site.subject.id.as_str()) {
            if old.input_hash == site.input_hash {
                reuse_mapping(&mut site, old);
            } else {
                site.predecessor_mappings
                    .insert(old.mapping_revision.clone());
            }
        }
        if let Some(old) = overlaps.get(&i) {
            let changed = old.len() > 1 || old.iter().any(|p| p.subject.id != site.subject.id);
            if changed {
                out.lineage.push(EntityLineage{predecessors:old.iter().map(|p|p.subject.clone()).collect(),successors:vec![site.subject.clone()],reason:"Source-supported physical site split or merge; provider IDs did not define identity".into()});
            }
        }
        out.sites.push(site);
    }
    // A documentary address has its own unresolved physical-site hypothesis. It
    // is never the identity of its person/employer, nor an invented GPS capture.
    let address_rows: Vec<_> = index
        .evidence
        .values()
        .filter_map(|e| match &e.feature {
            EvidenceFeature::LiteralField { field, literal, .. }
                if super::domains::canonical_field(field, field) == "documentary_address"
                    && !literal.trim().is_empty()
                    && scope::owner_document_row(index, e) =>
            {
                Some((e.clone(), literal.clone()))
            }
            _ => None,
        })
        .collect();
    let mut site_ids: BTreeSet<_> = out.sites.iter().map(|s| s.subject.id.clone()).collect();
    for (row, address) in address_rows {
        let id = format!(
            "document-site-{}",
            fingerprint(&(&row.root_sources, super::domains::normalize_name(&address)))?
        );
        let subject = SubjectRef {
            kind: SubjectKind::Place,
            id,
            generation: VERSION.into(),
            membership_revision: None,
        };
        let mut site = make_site(
            subject,
            row.root_sources.clone(),
            vec![],
            SpatialExtent::default(),
            Some(address),
            BTreeSet::from([row.id]),
        )?;
        if let Some(old) = prior_by_id.get(site.subject.id.as_str())
            && old.input_hash == site.input_hash
        {
            reuse_mapping(&mut site, old);
        }
        if site_ids.insert(site.subject.id.clone()) {
            out.sites.push(site);
        }
    }
    // Each home or workplace period is its own site, so the map lookup can
    // name its building. Built from every located photo there, not only the
    // owner's; they carry no recurrence rows, so they never split or merge
    // the owner's own sites.
    for base in super::routine::bases(&index.sources, &units) {
        let subject = SubjectRef {
            kind: SubjectKind::Place,
            id: super::routine::site_id(&base),
            generation: VERSION.into(),
            membership_revision: None,
        };
        // The densest spot places the site; the other photos still cite it.
        let sources: BTreeSet<String> = base.core_ids.iter().cloned().collect();
        let mut observations: Vec<_> = sources
            .iter()
            .filter_map(|s| observation(&index.sources[s]))
            .collect();
        central_first(&mut observations);
        let extent = extent(&observations);
        let mut site = make_site(
            subject,
            sources,
            observations,
            extent,
            None,
            BTreeSet::new(),
        )?;
        if let Some(old) = prior_by_id.get(site.subject.id.as_str())
            && old.input_hash == site.input_hash
        {
            reuse_mapping(&mut site, old);
        }
        if site_ids.insert(site.subject.id.clone()) {
            out.sites.push(site);
        }
    }
    let mut copy_roots = super::roots::Roots::default();
    let mut stmt=store.db.prepare("SELECT left_asset,right_asset FROM lineage WHERE confirmed=1 ORDER BY left_asset,right_asset")?;
    for pair in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (a, b) = pair?;
        if index.sources.contains_key(&a) && index.sources.contains_key(&b) {
            copy_roots.join(&a, &b);
        }
    }
    out.sites.retain(|site| {
        if routine_site(site) {
            true
        } else if site.observations.is_empty() {
            site.source_evidence_ids.iter().any(|id| {
                index
                    .evidence
                    .get(id)
                    .is_some_and(|row| scope::owner_document_row(index, row))
            })
        } else {
            site.source_ids
                .iter()
                .any(|source| scope::owner_source(index, source))
        }
    });
    for site in &mut out.sites {
        for source in &site.source_ids {
            if site.observations.is_empty() || routine_site(site) {
                continue;
            }
            let mut row = super::index::row(
                &index.sources[source],
                EvidenceFeature::Context {
                    feature: ContextFeature::GeographicRecurrence,
                    subjects: vec![site.subject.clone()],
                    polarity: Polarity::Positive,
                },
                VERSION,
                &units,
                BindingReliability::SourceBound,
            );
            row.copy_units = BTreeSet::from([copy_roots.label(source)]);
            row.dependencies.insert(Dependency {
                id: source.clone(),
                revision: fingerprint(&index.sources[source].metadata)?,
                kind: DependencyKind::Observed,
            });
            site.source_evidence_ids.insert(index.insert(row)?);
        }
        let dependencies = site
            .source_evidence_ids
            .iter()
            .map(|id| Dependency {
                id: id.clone(),
                revision: id.clone(),
                kind: DependencyKind::Observed,
            })
            .collect();
        let mut coverage = super::index::coverage();
        coverage.insert(
            "places".into(),
            DomainCoverage {
                state: if site.extent.coordinate.is_some() {
                    CoverageState::Assessed
                } else {
                    CoverageState::Partial
                },
                reason: if site.extent.coordinate.is_some() {
                    "Source-backed capture location; physical use is assessed separately"
                } else {
                    "Documentary address; exact capture location unknown"
                }
                .into(),
                examined_sources: site.source_ids.len(),
            },
        );
        index.entities.insert(
            site.subject.id.clone(),
            DossierEntity {
                subject: site.subject.clone(),
                entity_revision: fingerprint(&(&site.subject, &site.input_hash))?,
                display_label: site.display_label.clone(),
                aliases: vec![],
                origin: EntityOrigin::Geographic,
                owner: false,
                source_subject_links: dependencies,
                thumbnail_source: site.source_ids.first().cloned(),
                distinct_days: site
                    .source_ids
                    .iter()
                    .filter_map(|s| index.sources[s].capture_day.as_ref())
                    .collect::<BTreeSet<_>>()
                    .len(),
                coverage,
            },
        );
    }
    out.sites.sort_by(|a, b| a.subject.id.cmp(&b.subject.id));
    out.revision = projection_revision(&out)?;
    index.providers.insert(
        "geographic_identity".into(),
        ProviderState::Available {
            version: VERSION.into(),
        },
    );
    index.revision = index.analytical_revision()?;
    Ok(out)
}

fn routine_site(site: &GeographicSite) -> bool {
    site.subject.id.starts_with("routine-site-")
}

fn make_site(
    subject: SubjectRef,
    source_ids: BTreeSet<String>,
    observations: Vec<CoordinateObservation>,
    extent: SpatialExtent,
    source_name: Option<String>,
    source_evidence_ids: BTreeSet<String>,
) -> Result<GeographicSite> {
    let input_hash = fingerprint(&(
        VERSION,
        &subject,
        &source_ids,
        &observations,
        &extent,
        &source_name,
    ))?;
    let mut site = GeographicSite {
        subject,
        source_ids,
        observations,
        extent,
        source_name,
        input_hash,
        mapping_revision: String::new(),
        pack_set_hash: None,
        resolution: unavailable("Detailed local mapping has not been prepared"),
        resolved_geometry: None,
        display_label: String::new(),
        source_evidence_ids,
        predecessor_mappings: BTreeSet::new(),
    };
    site.display_label = site_label(&site);
    site.mapping_revision = mapping_revision(&site)?;
    Ok(site)
}
fn mapping_revision(s: &GeographicSite) -> Result<String> {
    fingerprint(&(
        &s.subject,
        &s.input_hash,
        &s.pack_set_hash,
        &s.resolution,
        &s.resolved_geometry,
    ))
}
/// Named buildings, venues and campuses this close name the site itself.
const BUILDING_M: f64 = 60.0;
/// A house number this close names a home or workplace.
const ADDRESS_M: f64 = 30.0;
/// A street this close gives a home or workplace its street.
const STREET_M: f64 = 100.0;

/// "Evergreen Towers, Main Street, Springfield": the nearest named building or
/// venue from the offline map, then for a home or workplace its street, then
/// the locality. A road alone never names a place someone visited.
fn site_label(site: &GeographicSite) -> String {
    let locality = site
        .extent
        .coordinate
        .and_then(|point| crate::localities::resolve(point.latitude_deg, point.longitude_deg));
    let nearest = |kinds: &[FeatureKind], within: f64| {
        site.resolution
            .candidates
            .iter()
            .filter(|c| kinds.contains(&c.kind))
            .filter(|c| c.contained || c.distance_m.is_some_and(|d| d <= within))
            .min_by(|a, b| {
                b.contained.cmp(&a.contained).then(
                    a.distance_m
                        .unwrap_or(f64::INFINITY)
                        .total_cmp(&b.distance_m.unwrap_or(f64::INFINITY)),
                )
            })
            .map(|c| c.name.clone())
    };
    if site.extent.coordinate.is_some() {
        let routine = routine_site(site);
        let building = nearest(
            &[
                FeatureKind::Building,
                FeatureKind::Place,
                FeatureKind::Campus,
            ],
            BUILDING_M,
        )
        // A house number names a home or workplace with its street.
        .or_else(|| {
            routine
                .then(|| nearest(&[FeatureKind::Address], ADDRESS_M))
                .flatten()
        });
        let contained = site
            .resolution
            .candidates
            .iter()
            .any(|c| c.contained && building.as_deref() == Some(c.name.as_str()));
        let street = routine
            .then(|| nearest(&[FeatureKind::Street], STREET_M))
            .flatten();
        let area = nearest(&[FeatureKind::Neighborhood], 0.0);
        let town = locality.as_ref().map(|l| l.locality.clone());
        let parts: Vec<String> = [building.clone(), street, area, town]
            .into_iter()
            .flatten()
            .fold(vec![], |mut parts, part| {
                if !parts.iter().any(|p: &String| p.eq_ignore_ascii_case(&part)) {
                    parts.push(part);
                }
                parts
            });
        if building.is_some() || routine && parts.len() > 1 {
            let label = parts.join(", ");
            // GPS is good to a few tens of metres: a building it does not
            // fall inside is the nearest landmark, not certainly the site.
            return if building.is_some() && !contained {
                format!("Near {label}")
            } else {
                label
            };
        }
    }
    if let Some(selected) = site
        .resolution
        .selected
        .as_ref()
        .filter(|s| s.kind != FeatureKind::Street || site.extent.coordinate.is_none())
    {
        return selected.name.clone();
    }
    match (&locality, site.extent.coordinate) {
        (Some(locality), _) => locality.label.clone(),
        (None, Some(_)) => "Observed location".into(),
        (None, None) => site
            .source_name
            .clone()
            .unwrap_or_else(|| "Observed location".into()),
    }
}

fn reuse_mapping(site: &mut GeographicSite, old: &GeographicSite) {
    site.mapping_revision = old.mapping_revision.clone();
    site.pack_set_hash = old.pack_set_hash.clone();
    site.resolution = old.resolution.clone();
    site.resolved_geometry = old.resolved_geometry.clone();
    site.display_label = site_label(site);
    site.predecessor_mappings = old.predecessor_mappings.clone();
}

/// Explicit bounded preparation. Importing/removing packs never mutates saved
/// publications, and successful unchanged site mappings do not repeat lookup.
pub fn prepare_plan(
    store: &Store,
    index: &EvidenceIndex,
    predictions: &[Prediction],
    packs_root: &Path,
    renderer: Option<&MapRenderer>,
) -> Result<MapPlan> {
    let mut copy = index.clone();
    let mut projection = augment(store, &mut copy)?;
    let started = Instant::now();
    let packs = maps::prepared_catalog(packs_root);
    let (packs, error) = match packs {
        Ok(p) => (p, None),
        Err(e) => (vec![], Some(e.to_string())),
    };
    let pack_set_hash = fingerprint(&packs.iter().map(|p| &p.manifest_hash).collect::<Vec<_>>())?;
    let mut lookups = 0;
    let deadline = started + Duration::from_secs(30);
    let mut verified = BTreeMap::new();
    for site in &mut projection.sites {
        if site.pack_set_hash.as_deref() == Some(&pack_set_hash)
            && site.resolution.lookup_complete
            && site.resolution.schema_version == maps::PLACE_RESOLUTION_VERSION
        {
            continue;
        }
        if lookups >= 128 || started.elapsed() >= Duration::from_secs(30) {
            projection.lookup_deferred += 1;
            continue;
        }
        lookups += 1;
        let previous = site.mapping_revision.clone();
        let relevant: Vec<_> = packs
            .iter()
            .filter(|p| {
                site.extent
                    .coordinate
                    .is_none_or(|c| p.manifest.coverage.contains(c))
            })
            .collect();
        let mut usable = vec![];
        let expected_packs = relevant.len();
        for pack in relevant {
            if !verified.contains_key(&pack.manifest_hash) {
                verified.insert(
                    pack.manifest_hash.clone(),
                    maps::verify_pack_until(pack, deadline).ok(),
                );
            }
            if let Some(Some(pack)) = verified.get(&pack.manifest_hash) {
                usable.push(pack.clone());
            }
        }
        if Instant::now() >= deadline {
            projection.lookup_deferred += 1;
            continue;
        }
        let result = maps::resolve_in_until(
            &usable,
            &PlaceQuery {
                coordinate: site.extent.coordinate,
                measured_accuracy_m: site.extent.measured_accuracy_m,
                capture_spread_m: site.extent.capture_spread_m,
                source_name: site.source_name.clone(),
            },
            deadline,
        );
        site.resolution = match result {
            Ok(r) => r,
            Err(e) => unavailable(&format!("Local place lookup unavailable: {e}")),
        };
        if usable.len() != expected_packs {
            site.resolution = unavailable(
                "A relevant local pack could not be verified; lookup remains retryable",
            );
        }
        if let Some(error) = &error {
            site.resolution = unavailable(&format!("Prepared map pack unavailable: {error}"));
        }
        site.resolved_geometry = site
            .resolution
            .selected
            .as_ref()
            .map(|s| s.geometry.clone());
        site.display_label = site_label(site);
        site.pack_set_hash = Some(pack_set_hash.clone());
        site.mapping_revision = mapping_revision(site)?;
        if site.mapping_revision != previous {
            site.predecessor_mappings.insert(previous);
        }
    }
    projection.revision = projection_revision(&projection)?;
    let body = serde_json::to_string(&projection)?;
    projection = store.write(|tx| {
        let key = format!("geographic_projection_revision:{}", projection.revision);
        if let Some(existing) = tx.store().get(&key)? {
            if existing != body {
                let saved = equivalent_saved_projection(&existing, &projection)?;
                // Keep the original immutable bytes and make CURRENT point to
                // those exact bytes. Downstream targets use the same decoded
                // projection that a subsequent read will observe.
                tx.set(CURRENT, &existing)?;
                return Ok(saved);
            }
        } else {
            tx.set(&key, &body)?;
        }
        tx.set(CURRENT, &body)?;
        Ok(projection)
    })?;
    let targets = map_targets(index, predictions, &projection)?;
    let target_fingerprint = fingerprint(&(VERSION, &targets))?;
    let render_basis = fingerprint(&(
        VERSION,
        &targets,
        &pack_set_hash,
        renderer.map(|r| (&r.sha256, &r.version)),
    ))?;
    let queue_id = format!("geographic-maps-{render_basis}");
    maps::plan_maps(store, &queue_id, &targets, packs_root, renderer)?;
    Ok(MapPlan {
        queue_id,
        geography_revision: projection.revision,
        target_fingerprint,
        input_revision: index.revision.clone(),
        target_count: targets.len(),
        lookup_deferred: projection.lookup_deferred,
    })
}

pub fn map_targets(
    index: &EvidenceIndex,
    predictions: &[Prediction],
    projection: &GeographicProjection,
) -> Result<Vec<MapTarget>> {
    Ok(bounded_map_targets(index, predictions, projection).0)
}

#[derive(Default)]
struct Targets {
    selected: BTreeMap<String, MapTarget>,
    limited: bool,
}
impl Targets {
    fn insert(&mut self, id: String, site_id: &str, extent: impl FnOnce() -> SpatialExtent) {
        // Keep a deterministic bounded set and avoid building geometry for omitted targets.
        if self.selected.len() == maps::MAX_MAP_TARGETS && !self.selected.contains_key(&id) {
            self.limited = true;
            if self
                .selected
                .last_key_value()
                .is_some_and(|(last, _)| last < &id)
            {
                return;
            }
            self.selected.pop_last();
        }
        self.selected.insert(
            id.clone(),
            MapTarget {
                id,
                site_id: site_id.into(),
                extent: extent(),
            },
        );
    }
}

pub(crate) fn bounded_map_targets(
    index: &EvidenceIndex,
    predictions: &[Prediction],
    projection: &GeographicProjection,
) -> (Vec<MapTarget>, bool) {
    let units = evidence_units::build(&inventory(index));
    let mut targets = Targets::default();
    let by_id: BTreeMap<_, _> = projection
        .sites
        .iter()
        .map(|s| (&s.subject.id, s))
        .collect();
    let site_extent = |s: &GeographicSite| {
        let mut e = s.extent.clone();
        if let Some(g) = &s.resolved_geometry {
            // Naming a long street does not imply that the observed site spans
            // its full length. Area identity can supply a supported footprint.
            if matches!(g, Geometry::Polygon(_) | Geometry::MultiPolygon(_)) {
                e.geometry.extend(g.points());
                e.framing_only = !matches!(g, Geometry::Polygon(rings) if rings.len() == 1);
            }
        }
        e
    };
    for prediction in predictions {
        for subject in &prediction.subjects {
            if let Some(site) = by_id.get(&subject.id) {
                let id = format!("{}/{}", prediction.id, site.subject.id);
                targets.insert(id, &site.subject.id, || site_extent(site));
            }
            if subject.kind == SubjectKind::Episode
                && let Some(episode) = units.episodes.iter().find(|e| e.id == subject.id)
            {
                let id = format!("{}/overview", prediction.id);
                targets.insert(id, &subject.id, || {
                    let geometry: Vec<_> = episode
                        .source_ids
                        .iter()
                        .filter(|source| scope::owner_source(index, source))
                        .filter_map(|s| coordinate(&index.sources[s]))
                        .collect();
                    SpatialExtent {
                        framing_only: geometry.len() >= 3,
                        geometry,
                        ..Default::default()
                    }
                });
                for site in &projection.sites {
                    if episode
                        .source_ids
                        .iter()
                        .any(|s| site.source_ids.contains(s))
                    {
                        let id = format!("{}/destination/{}", prediction.id, site.subject.id);
                        targets.insert(id, &site.subject.id, || site_extent(site));
                    }
                }
            }
        }
        // Documentary addresses retain a text-only card attached to the finding.
        if prediction.semantic_slot == "documentary_address" {
            for site in &projection.sites {
                if site.observations.is_empty()
                    && !site.source_ids.is_disjoint(&prediction.period.source_ids)
                {
                    let id = format!("{}/{}", prediction.id, site.subject.id);
                    targets.insert(id, &site.subject.id, || site_extent(site));
                }
            }
        }
    }
    let attached: BTreeSet<_> = targets
        .selected
        .values()
        .map(|target| target.site_id.clone())
        .collect();
    for site in &projection.sites {
        if !attached.contains(&site.subject.id) {
            let id = format!("site/{}", site.subject.id);
            targets.insert(id, &site.subject.id, || site_extent(site));
        }
    }
    (targets.selected.into_values().collect(), targets.limited)
}
pub fn ready_cards(store: &Store, plan: &MapPlan) -> Result<Vec<MapCard>> {
    maps::map_cards(store, &plan.queue_id)
}

/// Recheck map targets against the current analytical view at the publication
/// boundary. Runtime queue counters are irrelevant; geometry/targets must match.
pub fn ready_cards_checked(
    store: &Store,
    plan: &MapPlan,
    index: &EvidenceIndex,
    predictions: &[Prediction],
) -> Result<Vec<MapCard>> {
    let mut copy = index.clone();
    let projection = augment(store, &mut copy)?;
    let targets = map_targets(index, predictions, &projection)?;
    ensure!(
        fingerprint(&(VERSION, &targets))? == plan.target_fingerprint,
        "Map targets changed before publication; prepare a replacement plan"
    );
    ready_cards(store, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, lat: f64, lon: f64) -> CoordinateObservation {
        CoordinateObservation {
            source_id: id.into(),
            coordinate: Coordinate {
                latitude_deg: lat,
                longitude_deg: lon,
            },
            measured_accuracy_m: None,
            source_agreement_m: None,
            coordinate_sources: vec![],
        }
    }

    #[test]
    fn the_home_pin_sits_in_the_middle_of_its_spot_not_on_the_first_photo() {
        // Fictional Springfield: the lowest ID is a stray fix at the edge.
        let mut rows = vec![
            row("a", 10.004, 20.004),
            row("b", 10.0001, 20.0),
            row("c", 10.0, 20.0001),
            row("d", 10.0, 20.0),
            row("e", 9.9999, 20.0),
        ];
        central_first(&mut rows);
        assert_eq!(rows[0].source_id, "d");
        assert_eq!(rows.len(), 5);
        let anchor = extent(&rows).coordinate.unwrap();
        assert_eq!((anchor.latitude_deg, anchor.longitude_deg), (10.0, 20.0));
    }
}
