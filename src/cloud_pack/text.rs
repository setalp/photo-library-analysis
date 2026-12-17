//! Text read from photos and written about them: captions, album names and
//! signs, tickets and receipts. Unfiltered here; the pack filters every line
//! once it is chosen. Documents are kept only when the owner holds them, and
//! app screens are dropped.
use super::Dates;
use super::numbers::{self, CARD_WORDS, Kind, MONTH_WORDS, Numbers, day_date, label_at};
use crate::prediction::{EvidenceFeature, TranscriptionQuality, index::EvidenceIndex};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Shorter fragments say nothing a search could use.
const SHORTEST: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Source {
    Caption,
    Album,
    Sign,
}
impl Source {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Source::Caption => "caption",
            Source::Album => "album",
            Source::Sign => "text in photo",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub(crate) source: Source,
    pub(crate) text: String,
    /// A finding already uses it, so the photo text part leaves it out.
    pub(crate) used: bool,
    /// From a screenshot: says what was on a screen, not where it was taken.
    pub(crate) screen: bool,
    /// From a photo of a document: says what the paper says, not where it was.
    pub(crate) document: bool,
    /// Says something a reader can use: see `worth_alone`, plus the answer
    /// after a question or label in the same photo and a word seen on two
    /// or more days.
    pub(crate) worth: bool,
}

/// One text as read from a photo, before it is split into lines.
struct Read {
    source: Source,
    /// Where the reader found it: left, top, width and height, as parts of the photo.
    bbox: Option<[f64; 4]>,
    /// The reader's own number for it ("T3" is 3).
    number: usize,
    text: String,
    used: bool,
}

/// Text read from one photo in reading order: rows from top to bottom, each
/// row left to right, so a form's label sits beside its value. Texts without
/// a position follow, in the reader's own order. Returns indexes into `boxes`.
fn reading_order(boxes: &[(Option<[f64; 4]>, usize)]) -> Vec<usize> {
    let placed = |b: &Option<[f64; 4]>| b.filter(|b| b.iter().all(|n| n.is_finite()));
    let mut by_middle: Vec<(usize, [f64; 4])> = boxes
        .iter()
        .enumerate()
        .filter_map(|(i, (b, _))| Some((i, placed(b)?)))
        .collect();
    by_middle.sort_by(|a, b| {
        (a.1[1] + a.1[3] / 2.)
            .total_cmp(&(b.1[1] + b.1[3] / 2.))
            .then(boxes[a.0].1.cmp(&boxes[b.0].1))
    });
    // A text joins the row above when its middle falls within that row's
    // first text. Each row: its top and bottom, and its texts with their left edge.
    type Row = ([f64; 2], Vec<(usize, f64)>);
    let mut rows: Vec<Row> = vec![];
    for (i, b) in by_middle {
        let middle = b[1] + b[3] / 2.;
        match rows.last_mut() {
            Some((span, row)) if middle >= span[0] && middle <= span[1] => row.push((i, b[0])),
            _ => rows.push(([b[1], b[1] + b[3]], vec![(i, b[0])])),
        }
    }
    let mut order: Vec<usize> = rows
        .into_iter()
        .flat_map(|(_, mut row)| {
            row.sort_by(|a, b| a.1.total_cmp(&b.1).then(boxes[a.0].1.cmp(&boxes[b.0].1)));
            row.into_iter().map(|(i, _)| i)
        })
        .collect();
    let mut rest: Vec<usize> = (0..boxes.len())
        .filter(|&i| placed(&boxes[i].0).is_none())
        .collect();
    rest.sort_by_key(|&i| boxes[i].1);
    order.extend(rest);
    order
}

/// Per photo, its usable text lines, in a fixed order: captions, albums, then
/// text in the photo in reading order.
/// `numbers` runs on each text whole before it is split into lines, so a
/// number broken over two lines is found as one.
pub(crate) fn by_photo(
    index: &EvidenceIndex,
    visual: &BTreeMap<String, Value>,
    owner_documents: &BTreeSet<String>,
    used: &BTreeSet<String>,
    numbers: &mut dyn FnMut(&str) -> String,
) -> BTreeMap<String, Vec<Line>> {
    let medium = |source: &str| {
        let v = visual.get(source)?;
        Some((
            v["medium"].as_str().unwrap_or(""),
            v["layout"].as_str().unwrap_or(""),
        ))
    };
    let dropped = |source: &str| match medium(source) {
        Some(("screenshot", _)) => true,
        Some(("document", _)) | Some((_, "text_dominant")) => !owner_documents.contains(source),
        _ => false,
    };
    let mut read = BTreeMap::<String, Vec<Read>>::new();
    for (id, record) in &index.evidence {
        let EvidenceFeature::SourceText {
            literal,
            source_kind,
        } = &record.feature
        else {
            continue;
        };
        let source = match source_kind.as_str() {
            "caption" | "description" => Source::Caption,
            "ocr" if record.transcription == TranscriptionQuality::SupportedOcr => Source::Sign,
            _ => continue,
        };
        let region = record.sources.first();
        let bbox = region.and_then(|r| r.bbox);
        let number = region
            .and_then(|r| r.region_id.as_deref()?.strip_prefix('T')?.parse().ok())
            .unwrap_or(usize::MAX);
        let literal = numbers(literal);
        for photo in &record.root_sources {
            if source == Source::Sign && dropped(photo) {
                continue;
            }
            read.entry(photo.clone()).or_default().push(Read {
                source,
                bbox,
                number,
                text: literal.clone(),
                used: used.contains(id),
            });
        }
    }
    let mut lines = BTreeMap::<String, Vec<Line>>::new();
    for (photo, mut texts) in read {
        // A photo titled as a screenshot is one, whatever the image reader said.
        let screen = texts
            .iter()
            .any(|t| t.source == Source::Caption && screenshot_title(&t.text));
        let document = matches!(
            medium(&photo),
            Some(("document", _)) | Some((_, "text_dominant"))
        );
        // Captions first, in a fixed order; then the photo's own text as a person reads it.
        texts.sort_by(|a, b| (a.source, a.number, &a.text).cmp(&(b.source, b.number, &b.text)));
        let signs_at = texts.partition_point(|t| t.source != Source::Sign);
        let boxes: Vec<(Option<[f64; 4]>, usize)> = texts[signs_at..]
            .iter()
            .map(|t| (t.bbox, t.number))
            .collect();
        let order = (0..signs_at).chain(reading_order(&boxes).into_iter().map(|i| i + signs_at));
        let list = lines.entry(photo).or_default();
        // The text just before, however short: "Place of birth?" or "DOB".
        let mut before: Option<String> = None;
        for i in order {
            let t = &texts[i];
            for line in t.text.lines() {
                let text = line.trim().to_owned();
                let answer = t.source == Source::Sign && before.as_deref().is_some_and(asks);
                if t.source == Source::Sign && !text.is_empty() {
                    before = Some(text.clone());
                }
                list.push(Line {
                    source: t.source,
                    worth: worth_alone(t.source, &text) || document || answer,
                    text,
                    used: t.used,
                    screen,
                    document: t.source == Source::Sign && document,
                });
            }
        }
    }
    for (id, asset) in &index.sources {
        let albums: BTreeSet<String> = asset
            .copies
            .iter()
            .filter_map(|c| crate::metadata::album(&c.member))
            .collect();
        for album in albums {
            lines.entry(id.clone()).or_default().push(Line {
                source: Source::Album,
                text: album,
                used: false,
                screen: false,
                document: false,
                worth: true,
            });
        }
    }
    for list in lines.values_mut() {
        // By kind only (a stable sort): lines keep the order set above.
        list.sort_by_key(|l| l.source);
        let mut seen = BTreeSet::new();
        list.retain(|l| usable(&l.text) && seen.insert(super::names::fold(&l.text)));
    }
    lines.retain(|_, l| !l.is_empty());
    // A single word read on photos from two or more days is something's own
    // name (a shop, a brand, a magnet on a fridge), not a misread.
    let mut days = BTreeMap::<String, BTreeSet<&str>>::new();
    for (photo, list) in &lines {
        let Some(day) = index
            .sources
            .get(photo)
            .and_then(|a| a.capture_day.as_deref())
        else {
            continue;
        };
        for line in list.iter().filter(|l| !l.worth) {
            days.entry(super::names::fold(&line.text))
                .or_default()
                .insert(day);
        }
    }
    let recurring: BTreeSet<String> = days
        .into_iter()
        .filter(|(_, days)| days.len() >= 2)
        .map(|(text, _)| text)
        .collect();
    for list in lines.values_mut() {
        for line in list.iter_mut().filter(|l| !l.worth) {
            line.worth = recurring.contains(&super::names::fold(&line.text));
        }
    }
    lines
}

/// Whether a line says something by itself: the owner's own words (a
/// caption or an album's title), two or more real words, or one short
/// fragment that still carries a fact. A lone word read off a sign is
/// usually a misread or a shop's half-seen name, so it needs more.
pub(crate) fn worth_alone(source: Source, line: &str) -> bool {
    source != Source::Sign || informative(line) >= 2 || one_fact(line)
}

/// Words that end a form's label ("Place of birth", "Date of issue").
const LABEL_WORDS: &[&str] = &[
    "name",
    "surname",
    "date",
    "birth",
    "born",
    "dob",
    "place",
    "address",
    "city",
    "town",
    "district",
    "state",
    "country",
    "nationality",
    "sex",
    "gender",
    "school",
    "college",
    "university",
    "occupation",
    "profession",
    "employer",
    "issue",
    "issued",
    "expiry",
    "valid",
];

/// A question or a form's label: the text after it is its answer.
fn asks(line: &str) -> bool {
    let line = line.trim();
    if line.ends_with('?') || line.ends_with(':') {
        return true;
    }
    let words: Vec<String> = line
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.len() <= 4
        && words
            .last()
            .is_some_and(|w| LABEL_WORDS.contains(&w.as_str()))
}

/// A date ("16/06/1984", "2019-05-12", "12 May 2019"), a web address
/// ("example.com") or a model number ("FX30", "ILME-FX3A").
fn one_fact(line: &str) -> bool {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|'))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    let month = words.iter().any(|w| {
        let w = w.to_lowercase();
        MONTH_WORDS
            .iter()
            .any(|m| w == *m || (w.len() >= 3 && m.starts_with(&w)))
    });
    let year = words.iter().any(|w| {
        w.len() == 4
            && (w.starts_with("19") || w.starts_with("20"))
            && w.chars().all(|c| c.is_ascii_digit())
    });
    (month && year)
        || words
            .iter()
            .any(|w| day_date(w) || web_address(w) || model_number(w))
}

/// "example.com" or "www.shop.example.in": letters before a dot and a
/// short ending of letters. A file name is not one.
fn web_address(word: &str) -> bool {
    let lower = word.to_lowercase();
    let mut parts: Vec<&str> = lower.split('.').collect();
    let Some(end) = parts.pop() else {
        return false;
    };
    !parts.is_empty()
        && (2..=6).contains(&end.len())
        && end.chars().all(|c| c.is_ascii_lowercase())
        && parts
            .iter()
            .any(|p| p.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'))
        && !file_name(word)
}

/// A product's model ("FX30", "ILME-FX3A", "A320"): starts with a letter,
/// has two or more letters and some digits, each part one run of digits.
/// The pack's own labels ("P-04", "BANK-02") are not one.
fn model_number(word: &str) -> bool {
    let chars = word.chars().count();
    if !(3..=12).contains(&chars)
        || !word.starts_with(|c: char| c.is_ascii_alphabetic())
        || !word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        || word.chars().filter(|c| c.is_ascii_alphabetic()).count() < 2
        || !word.chars().any(|c| c.is_ascii_digit())
    {
        return false;
    }
    let chars: Vec<char> = word.chars().collect();
    let label = label_at(&chars, 0).is_some_and(|(end, _)| end == chars.len());
    let one_run = |part: &str| {
        let mut runs = 0;
        let mut in_digits = false;
        for c in part.chars() {
            if c.is_ascii_digit() && !in_digits {
                runs += 1;
            }
            in_digits = c.is_ascii_digit();
        }
        runs <= 1
    };
    !label && word.split('-').all(one_run)
}

/// Long enough, not an app screen's chrome, and not only digits and punctuation.
fn usable(line: &str) -> bool {
    let letters = line.chars().filter(|c| c.is_alphabetic()).count();
    if line.chars().count() < SHORTEST || letters < 3 {
        return false;
    }
    // A path or file name is noise: it says where a photo is stored.
    if file_name(line) {
        return false;
    }
    let lower = line.to_lowercase();
    const SCREEN: &[&str] = &[
        "battery",
        "wi-fi",
        "wifi",
        "lte",
        "5g",
        "4g",
        "airplane mode",
        "do not disturb",
        "swipe up",
        "slide to unlock",
        "tap to",
        "cancel",
        "done",
        "back",
        "settings",
        "share",
        "edit",
        "delete",
        "copy link",
        "notifications",
        "sign in",
        "log in",
        "password",
        "continue",
        "allow",
        "dismiss",
    ];
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .collect();
    let screen_words = words.iter().filter(|w| SCREEN.contains(w)).count()
        + SCREEN
            .iter()
            .filter(|s| s.contains(' ') && lower.contains(*s))
            .count();
    // "9:41 LTE 87%" or a row of button labels.
    let clock = lower.contains(':') && lower.contains('%');
    !(clock || (screen_words > 0 && screen_words * 2 >= words.len()) || machine_written(line))
}

/// How much a line says: its whole words of three or more letters, not
/// counting labels the pack put in ("BANK-12", "P-00"). "+ LICHI FAST" says
/// 2, "& HR HER" 1 and "A Thousand Splendid Suns" 3, as "A" is too short.
pub(crate) fn informative(line: &str) -> usize {
    line.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|' | '/'))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| {
            w.chars().filter(|c| c.is_alphabetic()).count() >= 3
                && w.chars()
                    .all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-' | '.'))
        })
        .count()
}

/// Text a camera, phone or app writes by itself: a default caption
/// ("OLYMPUS DIGITAL CAMERA", "SONY DSC"), a "Shot on …" watermark or a bare
/// "Screenshot" title. It names what made the picture, and a watermark is
/// often someone else's phone: never the owner's.
fn machine_written(line: &str) -> bool {
    let lower = line.trim().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect();
    let short = words.len() <= 6;
    short
        && (lower.contains("digital camera")
            || lower.contains("digital still camera")
            || lower.contains("exif_jpeg")
            || matches!(
                words.as_slice(),
                [_, "dsc"] | ["default"] | ["dcim"] | ["picture"] | ["image"]
            )
            || matches!(words.first(), Some(&"shot") | Some(&"captured"))
                && matches!(words.get(1), Some(&"on") | Some(&"by") | Some(&"with"))
            || screenshot_title(line))
}

/// "Screenshot" or "Screenshot 2019-05-02 at 10.14.03": the title a phone
/// gives a screenshot, which marks the photo as one.
fn screenshot_title(line: &str) -> bool {
    let lower = line.trim().to_lowercase();
    let lower = lower.replace(['_', '-'], " ");
    lower.strip_prefix("screenshot").is_some_and(|rest| {
        rest.split_whitespace().all(|w| {
            w == "at"
                || w.chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == ':')
        })
    })
}

/// File names and paths say where a photo is stored, not where it was taken.
fn file_name(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.split_whitespace().any(|w| {
        let w = w.trim_end_matches([',', ';', ')', '.', '|']);
        [
            ".jpg", ".jpeg", ".heic", ".png", ".mov", ".mp4", ".gif", ".webp", ".json",
        ]
        .iter()
        .any(|e| w.ends_with(e))
    }) || lower.contains("/users/")
        || lower.contains("takeout/")
        || lower.contains("google photos/")
}

/// Bank account and card numbers read from documents, hidden wherever they
/// appear, with a safe description. A photo whose date is typed in or in
/// conflict gives no year.
pub(crate) fn known_values(
    index: &EvidenceIndex,
    dates: Dates,
    visual: &BTreeMap<String, Value>,
    numbers: &mut Numbers,
) {
    let mut values = BTreeSet::new();
    for record in index.evidence.values() {
        if let EvidenceFeature::LiteralField { field, literal, .. } = &record.feature {
            let year = record
                .root_sources
                .iter()
                .filter_map(|s| dates.year(s))
                .min();
            values.insert((field.clone(), literal.clone(), year));
        }
    }
    for (source, observation) in visual {
        let photo_year = dates.year(source);
        for item in observation["documentary"].as_array().into_iter().flatten() {
            if let (Some(role), Some(value)) = (item["role"].as_str(), item["value"].as_str()) {
                values.insert((role.to_owned(), value.to_owned(), photo_year));
            }
        }
    }
    for (field, value, photo_year) in values {
        let Some((kind, what)) = kind_of(&field, &value) else {
            continue;
        };
        let when = photo_year
            .map(|y| format!(", on a document photographed in {y}"))
            .unwrap_or_default();
        numbers.add_known(kind, &value, &format!("{what}{when}"));
    }
}
/// What a document field holds, when it is a bank account or card number:
/// its name holds a card or account word, whole, and its value is shaped like
/// one. Anything else (an identity, reference or phone number, an address, an
/// amount, a bank's public branch code) is sent as written.
fn kind_of(field: &str, value: &str) -> Option<(Kind, &'static str)> {
    let words: Vec<String> = field
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let sort_code = has(&["sort"]) && has(&["code"]);
    if has(CARD_WORDS) && numbers::card_shaped(value) {
        Some((Kind::Card, "payment card number"))
    } else if (sort_code || has(&["bank", "account", "acct", "acc", "iban", "nib", "routing"]))
        && numbers::account_shaped(value)
    {
        Some((Kind::Bank, "bank account number"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_fragments_and_app_screens_are_dropped() {
        for line in [
            "OPEN",
            "12:30",
            "9:41 LTE 87%",
            "Cancel  Done",
            "Settings",
            "Tap to edit",
            "€ 4.50",
            "IMG_20190512_103000.jpg",
            "Saved to /Users/someone/Pictures",
            "Takeout/Google Photos/Trip",
        ] {
            assert!(!usable(line), "{line}");
        }
        for line in [
            "Café Lumière, Rua das Flores",
            "Boarding pass LIS to OPO",
            "Happy 40th birthday!",
            "Done and dusted at the summit of Ben Nevis",
        ] {
            assert!(usable(line), "{line}");
        }
    }

    #[test]
    fn a_short_fragment_with_a_fact_is_kept() {
        for line in [
            "DOB : 16/06/1984",
            "Valid until 2031-04-30",
            "12 May 2019",
            "shop.example.com",
            "ILME-FX3A",
            "FX30 clips",
        ] {
            assert!(worth_alone(Source::Sign, line), "{line}");
        }
        for line in [
            "VELTRA",
            "& HR HER",
            "P-04",
            "BANK-02",
            "photo.jpg",
            "X7KQ2P",
            "Maybe",
        ] {
            assert!(!worth_alone(Source::Sign, line), "{line}");
        }
        assert!(worth_alone(Source::Album, "Garden Party"));
        assert!(worth_alone(Source::Caption, "Lisbon"));
        for label in [
            "Place of birth?",
            "Name of your first school:",
            "DOB",
            "Place of issue",
        ] {
            assert!(asks(label), "{label}");
        }
        assert!(!asks("Fresh bread every morning"));
    }

    #[test]
    fn lines_that_say_more_rank_first() {
        assert_eq!(informative("A Thousand Splendid Suns"), 3);
        assert_eq!(informative("& HR HER"), 1);
        assert_eq!(informative("#BANK-73#"), 0);
        assert_eq!(informative("Rua das Flores 12, Porto"), 4);
        assert_eq!(informative("東京タワー"), 1);
    }

    #[test]
    fn what_a_camera_or_phone_writes_by_itself_is_dropped() {
        for line in [
            "OLYMPUS DIGITAL CAMERA",
            "KODAK Digital Still Camera",
            "SONY DSC",
            "OLYMPUS DIGITAL CAMERA - C 5050 Zoom",
            "Shot on Zorvo Note 7",
            "SHOT BY NOVA 5T",
            "Screenshot",
            "Screenshot_2019-05-02-10-14-03",
            "Screenshot 2023-01-04 at 10.14.03",
        ] {
            assert!(machine_written(line), "{line:?}");
            assert!(!usable(line), "{line:?}");
        }
        for line in [
            "Shot on the beach at sunset with Grandma",
            "The camera club's digital camera workshop, spring term, room 4",
            "Screenshot of the boarding pass",
            "Sunset over Lake Bled",
        ] {
            assert!(!machine_written(line), "{line:?}");
        }
    }

    #[test]
    fn text_is_read_row_by_row_left_to_right() {
        // A form read column by column: labels first, then values, then a footer
        // the reader gave no position.
        let b = |x: f64, y: f64| Some([x, y, 0.3, 0.04]);
        let boxes = vec![
            (b(0.05, 0.20), 1),  // Mother's first name?
            (b(0.05, 0.30), 2),  // Name of your first school?
            (b(0.55, 0.305), 3), // Brightwater Primary
            (b(0.55, 0.195), 4), // Odile
            (None, 5),           // page 1 of 2
            (b(0.05, 0.05), 6),  // Security questions
        ];
        assert_eq!(reading_order(&boxes), vec![5, 0, 3, 1, 2, 4]);
        assert_eq!(reading_order(&[(None, 2), (None, 1)]), vec![1, 0]);
    }

    #[test]
    fn only_bank_and_card_fields_shaped_like_one_are_known_values() {
        let kind = |field: &str, value: &str| kind_of(field, value).map(|k| k.0);
        assert_eq!(
            kind("payment_card", "4111 1111 1111 1111"),
            Some(Kind::Card)
        );
        assert_eq!(kind("Card number", "5555555555554444"), Some(Kind::Card));
        assert_eq!(kind("bank_account", "12345678"), Some(Kind::Bank));
        assert_eq!(
            kind("IBAN", "GB29 NWBK 6016 1331 9268 19"),
            Some(Kind::Bank)
        );
        assert_eq!(kind("Sort code", "12-34-56"), Some(Kind::Bank));
        // Sent as written: identity and reference numbers, a card that is an
        // ID, a branch code, an amount, an email, a phone number, an address.
        for (field, value) in [
            ("identification", "N1234567"),
            ("Aadhaar card", "1234 5678 9012"),
            ("Permanent account number", "ABCDE1234F"),
            ("Flight number", "TP1234"),
            ("Order number", "5555555555554444"),
            ("ifsc_code", "SBIN0001234"),
            ("Account balance", "1.250.000,00"),
            ("contact", "a1234@b.example"),
            ("phone_number", "+44 7700 900123"),
            ("address", "Rua Nova 1234, Porto"),
            ("name", "Rina Ferreira"),
            ("date_of_birth", "1990-02-01"),
            ("accountant", "12345678"),
        ] {
            assert_eq!(kind(field, value), None, "{field}: {value}");
        }
    }
}
