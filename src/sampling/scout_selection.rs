use super::{fill, interleave, reviewed_order, source_family};
use crate::{
    evidence_units::EvidenceUnits, geography::distance_km, metadata::fine_gps_usable, model::Asset,
    scouting::Person,
};
use chrono::{DateTime, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

const EVENT_GAP_SECONDS: i64 = 90 * 60;
const EVENT_RADIUS_KM: f64 = 2.0;
const MIN_MOMENT_GAP_SECONDS: u64 = 5 * 60;
pub(super) const FACE_DAY_LIMIT: usize = 4;
/// New animal probes per date that already had an animal sighting.
pub(super) const ANIMAL_DAY_LIMIT: usize = 6;

#[derive(Default)]
struct Session {
    id: usize,
    last_time: Option<i64>,
    anchor: Option<[f64; 2]>,
}

pub(super) struct Events<'a> {
    by_asset: BTreeMap<&'a str, EventPhoto<'a>>,
    count: usize,
}

struct EventPhoto<'a> {
    asset: &'a Asset,
    event: usize,
    day: Option<&'a str>,
    time: Option<i64>,
}

impl EventPhoto<'_> {
    fn same_moment(&self, other: &Self) -> bool {
        self.event == other.event
            && self
                .time
                .zip(other.time)
                .is_none_or(|(a, b)| a.abs_diff(b) < MIN_MOMENT_GAP_SECONDS)
    }
}

#[derive(Default)]
struct EventDay<'a> {
    trip: Option<&'a str>,
    depth: usize,
    rank: usize,
    candidates: Vec<&'a str>,
}

impl<'a> Events<'a> {
    pub(super) fn new(assets: &[&'a Asset]) -> Self {
        let mut dated = BTreeMap::<_, Vec<_>>::new();
        let mut undated = BTreeMap::<_, Vec<_>>::new();
        for asset in assets {
            if let Some(day) = trusted_day(asset) {
                let time = asset
                    .capture_utc
                    .as_deref()
                    .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
                    .map(|time| time.timestamp());
                dated.entry(day).or_default().push((*asset, time));
            } else {
                let folder = asset
                    .copies
                    .iter()
                    .filter_map(|copy| copy.member.rsplit_once('/').map(|(parent, _)| parent))
                    .min()
                    .unwrap_or("");
                undated
                    .entry((folder, source_family(asset)))
                    .or_default()
                    .push(*asset);
            }
        }
        let mut count = 0;
        let mut by_asset = BTreeMap::new();
        for (day, mut photos) in dated {
            photos.sort_unstable_by_key(|(a, time)| (time.unwrap_or(i64::MAX), a.id.as_str()));
            let mut sessions = Vec::<Session>::new();
            for (asset, time) in photos {
                let point = asset.gps.filter(|_| fine_gps_usable(asset));
                let session = sessions.iter().rposition(|session| {
                    session
                        .last_time
                        .zip(time)
                        .is_none_or(|(last, now)| now - last <= EVENT_GAP_SECONDS)
                        && session.anchor.zip(point).is_none_or(|(anchor, point)| {
                            distance_km(anchor, point) <= EVENT_RADIUS_KM
                        })
                });
                let index = session.unwrap_or_else(|| {
                    sessions.push(Session {
                        id: count,
                        ..Session::default()
                    });
                    count += 1;
                    sessions.len() - 1
                });
                let session = &mut sessions[index];
                session.anchor = session.anchor.or(point);
                session.last_time = time.or(session.last_time);
                by_asset.insert(
                    asset.id.as_str(),
                    EventPhoto {
                        asset,
                        event: session.id,
                        day: Some(day),
                        time,
                    },
                );
            }
        }
        for photos in undated.into_values() {
            for asset in photos {
                by_asset.insert(
                    asset.id.as_str(),
                    EventPhoto {
                        asset,
                        event: count,
                        day: None,
                        time: None,
                    },
                );
            }
            count += 1;
        }
        Self { by_asset, count }
    }

    pub(super) fn order(
        &self,
        ranked: impl IntoIterator<Item = String>,
        retained: &[String],
        event_limit: usize,
        day_limit: usize,
    ) -> Vec<String> {
        let mut events = vec![0usize; self.count];
        let mut days = BTreeMap::<_, usize>::new();
        let used: BTreeSet<_> = retained.iter().map(String::as_str).collect();
        for id in retained {
            let EventPhoto { event, day, .. } = self.by_asset[id.as_str()];
            events[event] += 1;
            *days.entry(day).or_default() += 1;
        }
        let mut ranked: Vec<_> = ranked
            .into_iter()
            .filter(|id| !used.contains(id.as_str()))
            .enumerate()
            .filter_map(|(rank, id)| {
                let EventPhoto { event, day, .. } = self.by_asset[id.as_str()];
                let layer = events[event];
                events[event] += 1;
                (layer < event_limit).then_some((layer, 0, rank, day, id))
            })
            .collect();
        // Across all queues and both tranches, give new events the earliest
        // slots. Within a layer favor dates with fewer picks, then base rank.
        ranked.sort_unstable_by_key(|&(layer, _, rank, _, _)| (layer, rank));
        for (_, day_rank, _, day, _) in &mut ranked {
            let count = days.entry(*day).or_default();
            *day_rank = *count;
            *count += 1;
        }
        ranked.sort_unstable_by_key(|&(layer, day_rank, rank, _, _)| (layer, day_rank, rank));
        ranked
            .into_iter()
            .filter(|(_, rank, _, day, _)| day.is_none() || *rank < day_limit)
            .map(|(_, _, _, _, id)| id)
            .collect()
    }

    pub(super) fn face_fill(
        &self,
        ranked: &[String],
        retained: &[String],
        cap: usize,
    ) -> Vec<String> {
        let capped = fill(
            retained,
            self.order(ranked.iter().cloned(), retained, usize::MAX, FACE_DAY_LIMIT),
            cap,
        );
        if capped.len() == cap {
            return capped;
        }
        // A small or heavily concentrated library can exhaust its distinct
        // dates before filling the requested scouting budget.
        fill(
            &capped,
            self.order(ranked.iter().cloned(), &capped, usize::MAX, usize::MAX),
            cap,
        )
    }

    pub(super) fn ocr(
        &self,
        assets: &[&Asset],
        seed: &str,
        retained: &[String],
        cap: usize,
    ) -> Vec<String> {
        let hinted: BTreeSet<_> = assets
            .iter()
            .filter(|asset| likely_text(asset))
            .map(|asset| asset.id.as_str())
            .collect();
        let ranked = reviewed_order(assets, &format!("{seed}/ocr-text"));
        let text_slots = cap.saturating_sub(retained.len()) * 2 / 3;
        let text = self.order(
            ranked
                .iter()
                .filter(|id| hinted.contains(id.as_str()))
                .cloned(),
            retained,
            2,
            usize::MAX,
        );
        let chosen = fill(retained, text, retained.len() + text_slots);
        let capped = fill(
            &chosen,
            self.order(ranked.clone(), &chosen, usize::MAX, usize::MAX),
            cap,
        );
        // Photos named or filed as documents are few and carry the most
        // identity information: read all of them, beyond the first share. They
        // count towards the later, larger cap, so a second tranche adds fewer
        // other photos when many documents were already read.
        let named: Vec<_> = ranked
            .into_iter()
            .filter(|id| {
                self.by_asset
                    .get(id.as_str())
                    .is_some_and(|photo| named_document(photo.asset))
            })
            .collect();
        // An earlier tranche may already hold its share of these, so the
        // allowance is counted against the cap rather than added per tranche.
        let limit = capped.len().max(cap + ALWAYS_READ_DOCUMENTS);
        fill(&capped, named, limit)
    }

    pub(super) fn same_day_faces(
        &self,
        ranked: &[String],
        retained: &[String],
        people: &[Person],
        units: &EvidenceUnits,
        allowance: usize,
    ) -> Vec<String> {
        if allowance < 2 {
            return vec![];
        }
        let mut groups_by_event = BTreeMap::<_, usize>::new();
        for person in people {
            for event in person
                .faces
                .iter()
                .filter_map(|f| self.by_asset.get(f.asset.as_str()))
                .map(|p| p.event)
                .collect::<BTreeSet<_>>()
            {
                *groups_by_event.entry(event).or_default() += 1;
            }
        }
        let trips: BTreeMap<_, _> = units
            .episodes
            .iter()
            .filter(|e| e.away_candidate)
            .map(|e| (e.id.as_str(), e.first != e.last))
            .collect();
        let mut retained_by_day = BTreeMap::<_, Vec<_>>::new();
        for id in retained {
            if let Some(day) = self.by_asset[id.as_str()].day {
                retained_by_day.entry(day).or_default().push(id.as_str());
            }
        }
        let mut days = BTreeMap::<_, EventDay<'_>>::new();
        for (rank, id) in ranked.iter().enumerate() {
            let photo = &self.by_asset[id.as_str()];
            let Some(day) = photo.day else { continue };
            let trip = units
                .source_units
                .get(id)
                .map(|u| u.episode_id.as_str())
                .filter(|id| trips.contains_key(id));
            let groups = groups_by_event.get(&photo.event).copied().unwrap_or(0);
            if (groups == 0 && trip.is_none()) || likely_text(photo.asset) {
                continue;
            }
            let options = days.entry(day).or_insert_with(|| EventDay {
                rank,
                ..EventDay::default()
            });
            options.trip = options.trip.or(trip);
            options.depth = options
                .depth
                .max(if groups >= 2 || trip.is_some_and(|id| trips[id]) {
                    FACE_DAY_LIMIT
                } else {
                    3
                });
            options.candidates.push(id.as_str());
        }

        let mut picks_by_day = BTreeMap::new();
        let mut trip_pools = BTreeMap::<_, Vec<_>>::new();
        let mut event_pools = BTreeMap::<_, Vec<_>>::new();
        for (day, options) in days {
            let mut chosen = retained_by_day.remove(day).unwrap_or_default();
            let already = chosen.len();
            for id in options.candidates {
                if chosen.len() >= options.depth {
                    break;
                }
                let photo = &self.by_asset[id];
                if chosen
                    .iter()
                    .all(|&prior| prior != id && !photo.same_moment(&self.by_asset[prior]))
                {
                    chosen.push(id);
                }
            }
            if chosen.len() >= 3 && chosen.len() > already {
                if let Some(trip) = options.trip {
                    trip_pools.entry(trip).or_default().push(day.to_owned());
                } else {
                    let month = day.get(..7).unwrap_or(day);
                    event_pools.entry(month).or_default().push(day.to_owned());
                }
                picks_by_day.insert(day, (options.rank, chosen.split_off(already)));
            }
        }

        // Rotate through trips and calendar months before taking another day
        // from the same pool. Keep each chosen date's additional picks together.
        let spread = |pools: BTreeMap<_, Vec<String>>| {
            let first_rank = |day: &String| picks_by_day[day.as_str()].0;
            let mut pools: Vec<_> = pools.into_values().collect();
            for dates in &mut pools {
                dates.sort_unstable_by_key(first_rank);
            }
            pools.sort_unstable_by_key(|dates| first_rank(&dates[0]));
            interleave(pools)
        };
        let mut picks = Vec::new();
        for day in interleave(vec![spread(trip_pools), spread(event_pools)]) {
            let (_, added) = &picks_by_day[day.as_str()];
            if picks.len() + added.len() <= allowance {
                picks.extend(added.iter().map(|&id| id.to_owned()));
            }
        }
        picks
    }

    pub(super) fn cross_day_faces(
        &self,
        ranked: impl IntoIterator<Item = String>,
        people: &[Person],
        units: &EvidenceUnits,
    ) -> Vec<String> {
        let mut places = BTreeMap::<_, BTreeSet<_>>::new();
        let mut episodes = BTreeMap::<_, BTreeSet<_>>::new();
        for person in people {
            let days: BTreeSet<_> = person
                .faces
                .iter()
                .filter_map(|face| self.by_asset.get(face.asset.as_str())?.day)
                .collect();
            let Some(&day) = days.first().filter(|_| days.len() == 1) else {
                continue;
            };
            for face in &person.faces {
                if let Some(unit) = units.source_units.get(&face.asset) {
                    episodes
                        .entry(unit.episode_id.as_str())
                        .or_default()
                        .insert(day);
                    if let Some(place) = unit.place_id.as_deref() {
                        places.entry(place).or_default().insert(day);
                    }
                }
            }
        }

        let different_day = |days: &BTreeSet<_>, day| days.len() > 1 || !days.contains(day);
        ranked
            .into_iter()
            .filter(|id| {
                let Some(day) = self.by_asset[id.as_str()].day else {
                    return false;
                };
                let Some(unit) = units.source_units.get(id) else {
                    return false;
                };
                let same_place = unit.place_id.as_deref().and_then(|place| places.get(place));
                same_place
                    .or_else(|| episodes.get(unit.episode_id.as_str()))
                    .is_some_and(|days| different_day(days, day))
            })
            .collect()
    }
}

impl Events<'_> {
    /// Unprobed photos from dates where the first tranche saw an animal, so
    /// one animal gets several sightings for appearance review. The same
    /// events come first, then the rest of each date; near-duplicates of a
    /// probed or chosen photo are skipped. Dates take turns, at most
    /// `ANIMAL_DAY_LIMIT` new photos each, `allowance` in all.
    pub(super) fn animal_days(
        &self,
        ranked: &[String],
        probed: &[String],
        sightings: &BTreeSet<String>,
        allowance: usize,
    ) -> Vec<String> {
        if allowance == 0 || sightings.is_empty() {
            return vec![];
        }
        let probed: BTreeSet<_> = probed.iter().map(String::as_str).collect();
        // Date -> (first sighting rank, events with sightings, probed photos)
        let mut days = BTreeMap::<&str, (usize, BTreeSet<usize>, Vec<&str>)>::new();
        for (rank, id) in ranked.iter().enumerate() {
            let Some(photo) = self.by_asset.get(id.as_str()) else {
                continue;
            };
            let Some(day) = photo.day else { continue };
            if sightings.contains(id) {
                let entry = days.entry(day).or_insert((rank, BTreeSet::new(), vec![]));
                entry.1.insert(photo.event);
            }
        }
        for id in &probed {
            if let Some(photo) = self.by_asset.get(id)
                && let Some(entry) = photo.day.and_then(|day| days.get_mut(day))
            {
                entry.2.push(id);
            }
        }
        let mut candidates = BTreeMap::<&str, (Vec<&str>, Vec<&str>)>::new();
        for id in ranked {
            let Some(photo) = self.by_asset.get(id.as_str()) else {
                continue;
            };
            let Some((_, events, _)) = photo.day.and_then(|day| days.get(day)) else {
                continue;
            };
            if probed.contains(id.as_str()) || likely_text(photo.asset) {
                continue;
            }
            let lists = candidates.entry(photo.day.unwrap()).or_default();
            if events.contains(&photo.event) {
                lists.0.push(id.as_str());
            } else {
                lists.1.push(id.as_str());
            }
        }
        let mut order: Vec<_> = days.iter().map(|(day, (rank, ..))| (*rank, *day)).collect();
        order.sort_unstable();
        let mut pools = Vec::new();
        for (_, day) in order {
            let Some((same_event, rest)) = candidates.remove(day) else {
                continue;
            };
            let mut seen = days[day].2.clone();
            let mut chosen = Vec::new();
            for id in same_event.into_iter().chain(rest) {
                if chosen.len() >= ANIMAL_DAY_LIMIT {
                    break;
                }
                let photo = &self.by_asset[id];
                if seen
                    .iter()
                    .all(|prior| !photo.same_moment(&self.by_asset[prior]))
                {
                    seen.push(id);
                    chosen.push(id.to_owned());
                }
            }
            pools.push(chosen);
        }
        let mut picks = interleave(pools);
        picks.truncate(allowance);
        picks
    }
}

fn trusted_day(asset: &Asset) -> Option<&str> {
    asset
        .capture_day
        .as_deref()
        .filter(|day| !asset.date_conflict && NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok())
}

/// Extra named documents read by OCR beyond the percentage-based pool.
pub(crate) const ALWAYS_READ_DOCUMENTS: usize = 300;

/// Document words in file, caption and album names in other languages.
const WORLD_DOCUMENT_WORDS: &[&str] = &[
    // Spanish / Portuguese
    "documento",
    "documentos",
    "pasaporte",
    "passaporte",
    "dni",
    "cédula",
    "cedula",
    "certificado",
    "título",
    "titulo",
    "diploma",
    "recibo",
    "factura",
    "nota",
    "receta",
    "receita",
    "licencia",
    "carteira",
    "identidade",
    "identidad",
    "rg",
    "cnh",
    "cpf",
    // French / Italian / Dutch / German
    "passeport",
    "carte",
    "attestation",
    "certificat",
    "diplôme",
    "facture",
    "reçu",
    "ordonnance",
    "documenti",
    "passaporto",
    "certificato",
    "ricevuta",
    "fattura",
    "paspoort",
    "rijbewijs",
    "diploma",
    "bewijs",
    "factuur",
    "ausweis",
    "personalausweis",
    "reisepass",
    "führerschein",
    "zeugnis",
    "urkunde",
    "bescheinigung",
    "rechnung",
    "quittung",
    "rezept",
    "dokument",
    "dokumente",
    // Turkish / Indonesian / Russian / Arabic
    "kimlik",
    "pasaport",
    "belge",
    "diploma",
    "fatura",
    "makbuz",
    "ehliyet",
    "ijazah",
    "paspor",
    "dokumen",
    "kwitansi",
    "паспорт",
    "документ",
    "документы",
    "справка",
    "диплом",
    "свидетельство",
    "чек",
    "квитанция",
    "جواز",
    "هوية",
    "شهادة",
    "وثيقة",
    "فاتورة",
    "إيصال",
    "إقامة",
];

/// Words in scripts written without spaces: matched anywhere in a name.
const WORLD_DOCUMENT_STEMS: &[&str] = &[
    "身份证",
    "护照",
    "证书",
    "发票",
    "收据",
    "驾驶证",
    "毕业证",
    "パスポート",
    "免許証",
    "マイナンバー",
    "保険証",
    "在留カード",
    "証明書",
    "領収書",
    "卒業証書",
    "診断書",
    "여권",
    "주민등록증",
    "운전면허",
    "증명서",
    "영수증",
    "졸업장",
];

/// A file, caption or album name that says this photo is a personal document.
pub(crate) fn named_document(asset: &Asset) -> bool {
    let has_hint = |value: &str| {
        value.split(|c: char| !c.is_alphabetic()).any(|word| {
            [
                "scan",
                "scanned",
                "camscanner",
                "document",
                "documents",
                "docs",
                "certificate",
                "certificates",
                "passport",
                "visa",
                "aadhaar",
                "aadhar",
                "pan",
                "pancard",
                "license",
                "licence",
                "identity",
                "idcard",
                "marksheet",
                "transcript",
                "reportcard",
                "degree",
                "diploma",
                "resume",
                "payslip",
                "offerletter",
                "insurance",
                "prescription",
                "boardingpass",
                "ticket",
                "tickets",
                "invoice",
                "receipt",
                "statement",
            ]
            .iter()
            .any(|hint| word.eq_ignore_ascii_case(hint))
                || WORLD_DOCUMENT_WORDS.contains(&word.to_lowercase().as_str())
        }) || WORLD_DOCUMENT_STEMS.iter().any(|stem| value.contains(stem))
    };
    asset
        .copies
        .iter()
        .any(|copy| has_hint(copy.member.rsplit('/').next().unwrap_or("")))
        || asset.metadata.values.iter().any(|value| {
            matches!(value.field.as_str(), "title" | "description" | "album")
                && value.value.as_str().is_some_and(has_hint)
        })
}

fn likely_text(asset: &Asset) -> bool {
    let has_hint = |value: &str| {
        value.split(|c: char| !c.is_alphabetic()).any(|word| {
            [
                "screenshot",
                "scan",
                "scanned",
                "camscanner",
                "pdf",
                "document",
                "receipt",
                "invoice",
                "certificate",
                "statement",
                "ticket",
                "boardingpass",
                "invitation",
                "transcript",
                "reportcard",
            ]
            .iter()
            .any(|hint| word.eq_ignore_ascii_case(hint))
        })
    };
    asset.origin == "possible_screenshot"
        || asset
            .copies
            .iter()
            .any(|copy| has_hint(copy.member.rsplit('/').next().unwrap_or("")))
        || asset.metadata.values.iter().any(|value| {
            matches!(value.field.as_str(), "title" | "description" | "software")
                && value.value.as_str().is_some_and(has_hint)
        })
}

#[cfg(test)]
mod document_name_tests {
    use super::*;
    use crate::model::{Metadata, Occurrence};

    fn named(member: &str) -> Asset {
        Asset {
            id: member.into(),
            kind: "still".into(),
            copies: vec![Occurrence {
                archive: "fixture".into(),
                member: format!("Takeout/Photos/{member}"),
                index: 0,
                bytes: 1,
            }],
            metadata: Metadata::default(),
            capture_day: None,
            capture_utc: None,
            date_conflict: false,
            gps: None,
            gps_conflict: false,
            origin: "camera".into(),
        }
    }

    #[test]
    fn document_file_names_are_recognised_in_many_languages() {
        for member in [
            "Reisepass_2020.jpg",
            "personalausweis vorne.jpg",
            "Passeport.png",
            "carteira de identidade.jpg",
            "Паспорт.jpg",
            "جواز.jpg",
            "パスポート写真.jpg",
            "身份证正面.jpg",
            "여권 사본.jpg",
            "Passport scan.jpg",
        ] {
            assert!(named_document(&named(member)), "{member}");
        }
        for member in ["IMG_2041.jpg", "Strand 2020.jpg", "生日快乐.jpg"] {
            assert!(!named_document(&named(member)), "{member}");
        }
    }
}
