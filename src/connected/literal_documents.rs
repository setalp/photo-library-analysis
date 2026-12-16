//! Typed baseline for explicit printed labels. No inferred identity, attendance,
//! condition, medication use or venue role. Complex/ambiguous prose stays with Gemma.
use super::{document_policy as policy, extraction::Packet};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const METHOD: &str = "atlas-literal-document-fields-3; explicit printed label/value; unverified OCR; no library-owner link";
/// An OCR row read confidently enough to be used. The proposer and the
/// validator read a document's layout from the same rows.
pub(crate) fn reliable(row: &Value) -> bool {
    row["confidence"]
        .as_f64()
        .is_some_and(|c| (crate::prediction::policy::OCR_USABLE_CONFIDENCE..=1.).contains(&c))
}
pub struct Proposals {
    pub facts: Vec<Value>,
    pub all_rows_accounted: bool,
}
pub fn propose(packet: &Packet) -> Proposals {
    let rows = packet.rows.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut covered = BTreeSet::new();
    let mut subjects = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let text = row["text"].as_str().unwrap_or("");
        if text.trim().is_empty() {
            covered.insert(i);
        }
        if reliable(row)
            && let Some((label, value)) = policy::split_label_value(text)
            && policy::subject_label(label)
            && !value.trim().is_empty()
            && !value.contains([':', '：', 'ः'])
        {
            subjects.insert((value.trim().to_owned(), text.to_owned()));
            covered.insert(i);
        }
    }
    // Several labelled people or an oversized/partitioned record cannot establish
    // which person owns each field. Leave subjects empty in that case.
    let subject = if subjects.len() == 1 {
        subjects.first().cloned()
    } else {
        None
    };
    let mut facts = vec![];
    for (i, row) in rows.iter().enumerate() {
        if covered.contains(&i) || !reliable(row) {
            continue;
        }
        let text = row["text"].as_str().unwrap_or("");
        let Some((label, value)) = policy::split_label_value(text) else {
            continue;
        };
        let Some(kind) = policy::literal_kind(label) else {
            continue;
        };
        if value.trim().is_empty() || value.contains([':', '：', 'ः']) {
            continue;
        }
        let mut quote = text.to_owned();
        let mut regions = vec![row["id"].clone()];
        if kind == "health_result" {
            // Only an explicitly adjacent reference-range row can be attached.
            // A distant range may belong to a different test or column.
            if let Some(next) = rows.get(i + 1)
                && reliable(next)
                && let Some((label, _)) =
                    policy::split_label_value(next["text"].as_str().unwrap_or(""))
                && policy::reference_label(label)
            {
                quote.push('\n');
                quote.push_str(next["text"].as_str().unwrap());
                regions.push(next["id"].clone());
                covered.insert(i + 1);
            }
            if !value.chars().any(char::is_numeric) {
                continue;
            }
        }
        let (name, name_quote) = subject.clone().unwrap_or_default();
        facts.push(json!({"kind":kind,"label":label.trim(),"value":if kind=="health_result"{quote.as_str()}else{value.trim()},"quote":quote,"regions":regions,"subject":name,"subject_quote":name_quote,"document_date":"","relationship":null}));
        covered.insert(i);
    }
    layout_fields(rows, subject, &mut covered, &mut facts);
    Proposals {
        all_rows_accounted: !facts.is_empty() && covered.len() == rows.len(),
        facts,
    }
}

/// A card's own number printed without a label, in any country's layout: one
/// row of capital Latin letters and digits, whole or in groups split by single
/// spaces, hyphens or dots ("X1234567", "1234 5678 9012", "123.456.789-01"), with at
/// least four digits and 6 to 20 letters and digits (at least 8 digits when
/// there are no letters). A printed date is not one; phone, payment card and
/// bank account numbers are told apart by their context, see [`contact_kind`].
pub(crate) fn card_number(text: &str) -> bool {
    let text = text.trim();
    let groups: Vec<&str> = text.split([' ', '-', '.']).collect();
    let characters: usize = groups.iter().map(|g| g.chars().count()).sum();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    groups.iter().all(|g| {
        !g.is_empty()
            && g.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    }) && (6..=20).contains(&characters)
        && digits >= if digits == characters { 8 } else { 4 }
        && !super::extraction::printed_date(text)
}

/// A phone number's printed shape: digits with spaces, hyphens, dots,
/// brackets or slashes, an optional leading "+", and 7 to 15 digits.
pub(crate) fn phone_shaped(text: &str) -> bool {
    let text = text.trim();
    let body = text.strip_prefix('+').unwrap_or(text);
    let digits = body.chars().filter(char::is_ascii_digit).count();
    !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '.' | '(' | ')' | '/'))
        && (7..=15).contains(&digits)
        && !super::extraction::printed_date(text)
}

/// A payment card number: 13 to 19 digits, whole or grouped, passing the
/// card check digit (Luhn), on a document that reads as a payment card or
/// labels it as one.
pub(crate) fn payment_card(text: &str, document: &str) -> bool {
    let text = text.trim();
    let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(10)).collect();
    text.chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-'))
        && (13..=19).contains(&digits.len())
        && luhn(&digits)
        && policy::matches(document, super::world_labels::PAYMENT_CARD_MARKERS)
}

fn luhn(digits: &[u32]) -> bool {
    digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            if i % 2 == 1 {
                if d * 2 > 9 { d * 2 - 9 } else { d * 2 }
            } else {
                *d
            }
        })
        .sum::<u32>()
        % 10
        == 0
}

/// An international bank account number (IBAN): two letters, two check
/// digits and 11 to 30 letters or digits, spaces allowed, passing its
/// mod-97 check.
pub(crate) fn iban(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    let c: Vec<char> = compact.chars().collect();
    if !(15..=34).contains(&c.len())
        || !c[..2].iter().all(char::is_ascii_uppercase)
        || !c[2..4].iter().all(char::is_ascii_digit)
        || !c
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return false;
    }
    let mut remainder = 0u64;
    for ch in c[4..].iter().chain(&c[..4]) {
        let value = ch.to_digit(36).unwrap() as u64;
        for d in value.to_string().chars() {
            remainder = (remainder * 10 + d.to_digit(10).unwrap() as u64) % 97;
        }
    }
    remainder == 1
}

/// An account number printed after a bank account label: 6 to 34 letters and
/// digits, at least 6 of them digits, grouped or whole.
fn account_number(text: &str) -> bool {
    let text = text.trim();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let characters = text.chars().filter(char::is_ascii_alphanumeric).count();
    text.chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, ' ' | '-'))
        && (6..=34).contains(&characters)
        && digits >= 6
        && !super::extraction::printed_date(text)
        && !sort_code(text)
}

/// A UK-style sort code ("12-34-56"): it names a bank branch, never an
/// account, even under an account heading in side-by-side columns.
fn sort_code(text: &str) -> bool {
    let parts: Vec<&str> = text.trim().split('-').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
}

/// The value after a label on the same row ("Mobile: 555 0100"), when the
/// label part matches one of `labels`.
fn after_label<'a>(text: &'a str, labels: &[&str]) -> Option<&'a str> {
    let (label, value) = text.split_once([':', '：'])?;
    (policy::matches(label, labels) && !value.trim().is_empty()).then_some(value.trim())
}

/// A row that ends an address block: words, then a postcode-like run (3 to 10
/// letters and digits, at least 3 digits) at its end, and no printed label or
/// date. A number printed right below it is contact information.
fn ends_address(row: &str) -> bool {
    let row = row.trim();
    let last = row
        .rsplit([' ', '-', ','])
        .find(|t| !t.is_empty())
        .unwrap_or("");
    row.chars().any(char::is_alphabetic)
        && !row.contains([':', '：'])
        && !policy::birth_label(row)
        && !super::extraction::printed_date(row)
        && (3..=10).contains(&last.chars().count())
        && last.chars().filter(char::is_ascii_digit).count() >= 3
        && last.chars().all(|c| c.is_ascii_alphanumeric())
        && last.len() < row.len()
}

/// Whether the account number printed on row `at` is a bank account's: a
/// bank's code (IFSC, SWIFT, BIC, sort code, routing number) or an IBAN on
/// the number's own row or the row beside it, or a bank word there in a
/// label's place: in the row's label ("Bank:", "Savings Bank Account No:") or
/// a row that reads as a name ("Springfield Bank"). A bank code printed
/// elsewhere (a bill's own payment details) or a bank word in a sentence
/// ("pay at any bank") is not enough.
fn bank_account_row(rows: &[&str], at: usize) -> bool {
    use super::world_labels::{BANK_CODES, BANK_WORDS};
    (at.saturating_sub(1)..=at + 1)
        .filter_map(|i| rows.get(i))
        .any(|r| {
            let (label, value) = policy::split_label_value(r).unwrap_or((r, ""));
            policy::matches(r, BANK_CODES)
                || iban(if value.is_empty() { r } else { value })
                || (policy::matches(label, BANK_WORDS)
                    && (name_like(label)
                        || (!value.trim().is_empty() && label.split_whitespace().count() <= 4)))
                || (policy::matches(value, BANK_WORDS) && name_like(value))
        })
}

/// Whether a row reads as a name or a heading, not a sentence: at most six
/// words, no sentence punctuation, and every word that has a letter case
/// starts with a capital except short joining words ("of", "de", "van"). In
/// a script without letter case, at most four words.
fn name_like(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '-' | '/' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .collect();
    let cased = |w: &str| {
        w.chars()
            .next()
            .is_some_and(|c| c.is_lowercase() || c.is_uppercase())
    };
    !words.is_empty()
        && !text.trim_end().ends_with(['.', '!', '?', '।', '。'])
        && if words.iter().any(|w| cased(w)) {
            words.len() <= 6
                && words.iter().filter(|w| cased(w)).all(|w| {
                    w.chars().next().is_some_and(char::is_uppercase) || w.chars().count() <= 3
                })
        } else {
            words.len() <= 4
        }
}

/// Whether `value` is a bank account number on the document `rows`: an IBAN,
/// or a number on a row labelled (on it or right above it) as an account,
/// with bank evidence near it, see [`bank_account_row`].
pub(crate) fn bank_account(rows: &[&str], value: &str) -> bool {
    use super::world_labels::ACCOUNT_LABELS;
    let value = value.trim();
    iban(value)
        || (!value.is_empty()
            && !sort_code(value)
            && rows.iter().enumerate().any(|(at, row)| {
                row.contains(value)
                    && (policy::matches(&row.replace(value, ""), ACCOUNT_LABELS)
                        || at
                            .checked_sub(1)
                            .is_some_and(|p| policy::matches(rows[p], ACCOUNT_LABELS)))
                    && bank_account_row(rows, at)
            }))
}

/// Whether a phone's label names someone other than the document's person:
/// a parent's, a spouse's, a guardian's or an emergency contact's number.
pub(crate) fn someone_elses_phone(label: &str) -> bool {
    use super::world_labels::{OTHER_PERSON_PHONE_LABELS, RELATIVE_MARKERS};
    policy::matches(label, RELATIVE_MARKERS) || policy::matches(label, OTHER_PERSON_PHONE_LABELS)
}

/// What the number-like row `at` is, by its own shape and the rows around
/// it: a payment card or bank account number (never an identity number), or a
/// phone number. Returns the kind, its label and the value.
fn contact_kind<'a>(
    rows: &[&'a str],
    at: usize,
    document: &str,
    card: bool,
) -> Option<(&'static str, &'static str, &'a str)> {
    use super::world_labels::{ACCOUNT_LABELS, PHONE_LABELS};
    let text = rows[at].trim();
    let previous = at.checked_sub(1).map(|p| rows[p]);
    let labelled = |labels: &[&str]| previous.is_some_and(|p| policy::matches(p, labels));
    // "Account number" alone is as often a utility, shop or insurance account:
    // a bank account needs bank evidence near it.
    let bank = || bank_account_row(rows, at);
    if payment_card(text, document) {
        return Some(("payment_card", "Payment card number", text));
    }
    if iban(text) {
        return Some(("bank_account", "Bank account number", text));
    }
    if let Some(value) =
        after_label(text, ACCOUNT_LABELS).filter(|v| iban(v) || (account_number(v) && bank()))
    {
        return Some(("bank_account", "Bank account number", value));
    }
    if labelled(ACCOUNT_LABELS) && account_number(text) && bank() {
        return Some(("bank_account", "Bank account number", text));
    }
    if let Some(value) = after_label(text, PHONE_LABELS).filter(|v| phone_shaped(v)) {
        return Some(("phone", "Phone", value));
    }
    // Under an address a number is a phone, except on an identity card,
    // whose long ID number often sits right under the holder's address.
    if phone_shaped(text)
        && (text.starts_with('+')
            || labelled(PHONE_LABELS)
            || (!card && previous.is_some_and(ends_address)))
    {
        return Some(("phone", "Phone", text));
    }
    None
}

/// The date printed right after a birth label in any language: "DOB :
/// 01/02/1990", "Date of birth 01 FEB 1990", "Geburtsdatum 01.02.1990",
/// "生年月日1990年2月1日".
fn labelled_birth_date(text: &str) -> Option<&str> {
    if !policy::birth_label(text) {
        return None;
    }
    let separator = |c: char| c.is_whitespace() || matches!(c, ':' | '：');
    // Byte spans of the row's tokens.
    let mut tokens = vec![];
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (separator(c), start) {
            (true, Some(s)) => {
                tokens.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    let labels: Vec<String> = super::world_labels::birth_labels()
        .map(|l| policy::fold(l.trim_end_matches('*')))
        .collect();
    let after_label = |at: usize| {
        let before = policy::fold(&text[..at]);
        let before = before.trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, ':' | '：' | '-' | '/' | '.' | ',' | 'ः')
        });
        labels.iter().any(|l| before.ends_with(l.as_str()))
    };
    for (k, &(s, e)) in tokens.iter().enumerate() {
        // A date may follow its label without a space ("生年月日1990年2月1日").
        let digit = text[s..e]
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|(i, _)| s + i);
        for begin in [Some(s), digit].into_iter().flatten() {
            for &(_, end) in tokens[k..].iter().take(3) {
                let candidate = &text[begin..end];
                if super::extraction::printed_date(candidate) && after_label(begin) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Rows below a person's name within which a phone number is read as theirs.
const PHONE_NEAR_NAME_ROWS: usize = 6;

/// Fields a document's layout states without printed labels: an identity
/// card's holder, number and birth date, and a rent receipt's payer and
/// rented address. Each still passes the same quote and subject checks.
fn layout_fields(
    rows: &[Value],
    labelled_subject: Option<(String, String)>,
    covered: &mut BTreeSet<usize>,
    facts: &mut Vec<Value>,
) {
    let texts: Vec<&str> = rows
        .iter()
        .filter(|r| reliable(r))
        .map(|r| r["text"].as_str().unwrap_or(""))
        .collect();
    let all = texts.join("\n");
    let card = policy::identity_card(&all);
    let payer = texts
        .iter()
        .find_map(|t| policy::receipt_payer(t).map(|p| (p, *t)));
    let holder = card
        .then(|| policy::card_holder_line(&texts))
        .flatten()
        .map(|(h, row)| (h.to_owned(), row.to_owned()));
    // A birth date or card number already read from its printed label is the
    // one: the layout adds no second.
    let mut birth_date = facts.iter().any(|f| f["kind"] == "birth_date");
    let mut number = facts.iter().any(|f| f["kind"] == "identification");
    // A number printed right under an identity number label is the card's own
    // number; only without one does the first unlabelled number count.
    let is_number =
        |j: usize| card_number(texts[j]) && contact_kind(&texts, j, &all, card).is_none();
    let labelled_number = (1..texts.len()).find(|&j| {
        is_number(j) && policy::supports("identification", &texts[j - 1].to_lowercase())
    });
    // Index among the reliable rows, which the validator also reads.
    let mut k: usize = 0;
    for (i, row) in rows.iter().enumerate() {
        if !reliable(row) {
            continue;
        }
        k += 1;
        if covered.contains(&i) {
            continue;
        }
        let text = row["text"].as_str().unwrap_or("").trim();
        let previous = k.checked_sub(2).and_then(|j| texts.get(j)).copied();
        let (kind, label, value, quote, regions) = if let Some((kind, label, value)) =
            contact_kind(&texts, k - 1, &all, card)
        {
            // Phone, payment card and bank account numbers are their own
            // kinds, never an identity number.
            (
                kind,
                label,
                value.to_owned(),
                text.to_owned(),
                vec![row["id"].clone()],
            )
        } else if card && !number && labelled_number.map_or(is_number(k - 1), |j| j == k - 1) {
            // The labelled number, or else the first unlabelled one; later
            // ones are usually a serial or a virtual ID.
            (
                "identification",
                "Identity card number",
                text.to_owned(),
                text.to_owned(),
                vec![row["id"].clone()],
            )
        } else if card
            && !birth_date
            && let Some(date) = labelled_birth_date(text)
        {
            (
                "birth_date",
                "Date of birth",
                date.to_owned(),
                text.to_owned(),
                vec![row["id"].clone()],
            )
        } else if card
            && !birth_date
            && super::extraction::printed_date(text)
            && let Some(prev) = previous.filter(|p| policy::birth_label(p))
            && let Some(prev_row) = i.checked_sub(1).and_then(|j| rows.get(j))
            && prev_row["text"].as_str().map(str::trim) == Some(prev.trim())
        {
            // "Date of birth" printed on the row above the date (passports).
            (
                "birth_date",
                "Date of birth",
                text.to_owned(),
                format!("{prev}\n{text}"),
                vec![prev_row["id"].clone(), row["id"].clone()],
            )
        } else if card
            && !birth_date
            && super::extraction::printed_date(text)
            && policy::unlabelled_birth_date(&texts, k - 1)
        {
            (
                "birth_date",
                "Date of birth",
                text.to_owned(),
                text.to_owned(),
                vec![row["id"].clone()],
            )
        } else if let Some(at) = policy::find_ascii(text, "located at ")
            // Only the rented property of a receipt or lease, not an office.
            .filter(|_| {
                policy::matches(
                    text,
                    &[
                        "rent", "rented", "rental", "lease", "leased", "property", "premises",
                    ],
                )
            })
        {
            // "...rent of property located at First Floor, 12 Main Road" and
            // its continuation row, up to the rental period.
            let period = " for the period";
            let rest = &text[at + "located at ".len()..];
            let ended = policy::find_ascii(rest, period);
            let mut value = rest[..ended.unwrap_or(rest.len())].trim().to_owned();
            let mut quote = text.to_owned();
            let mut regions = vec![row["id"].clone()];
            // A continuation row carries the rest of the address: up to the
            // rental period, or a postcode line. A signature or role line
            // ("Landlord") is not part of it.
            if ended.is_none()
                && let Some(next) = rows.get(i + 1).filter(|n| reliable(n))
                && let Some(more) = next["text"].as_str()
                && policy::split_label_value(more).is_none()
            {
                let cut = policy::find_ascii(more, period);
                let part = more[..cut.unwrap_or(more.len())].trim();
                if !part.is_empty() && (cut.is_some() || part.chars().any(|c| c.is_ascii_digit())) {
                    value = format!("{value}\n{part}");
                    quote = format!("{quote}\n{more}");
                    regions.push(next["id"].clone());
                    covered.insert(i + 1);
                }
            }
            if value.trim().is_empty() {
                continue;
            }
            ("address", "Rented property address", value, quote, regions)
        } else {
            continue;
        };
        birth_date |= kind == "birth_date";
        number |= kind == "identification";
        // A labelled subject names the person for every fact; otherwise a
        // card's holder, or a rent receipt's payer for its rented address.
        // Contact and financial numbers on a business document (an invoice,
        // a receipt, a delivery note) are the business's: no subject.
        let business = !card
            && policy::matches(
                &all.to_lowercase(),
                super::world_labels::BUSINESS_DOCUMENT_MARKERS,
            );
        let contact = matches!(kind, "phone" | "payment_card" | "bank_account");
        let subject = labelled_subject
            .clone()
            .or_else(|| holder.clone())
            .or_else(|| {
                (kind == "address")
                    .then_some(payer)
                    .flatten()
                    .map(|(p, line)| (p.to_owned(), line.to_owned()))
            });
        // A phone is the person's only when printed in their own details,
        // a few lines below their name; a letterhead's, an issuer's or a
        // clinic's number sits elsewhere and belongs to no one named.
        let own_details = |(_, line): &(String, String)| {
            texts
                .iter()
                .position(|t| t.trim() == line.trim())
                .is_some_and(|at| {
                    (1..=PHONE_NEAR_NAME_ROWS).contains(&(k - 1).saturating_sub(at)) && k - 1 > at
                })
        };
        // A phone labelled as a parent's, a spouse's or an emergency
        // contact's is not the named person's own, however near their name.
        // The row above labels a bare number when it names a phone, or when
        // it is a heading of its own ("Emergency Contact") naming another
        // person.
        let label_text = if value == text {
            previous.filter(|p| {
                policy::matches(p, super::world_labels::PHONE_LABELS)
                    || (policy::split_label_value(p).is_none() && someone_elses_phone(p))
            })
        } else {
            Some(text)
        };
        let someone_else = kind == "phone"
            && label_text.is_some_and(|l| someone_elses_phone(&l.replace(value.as_str(), "")));
        let (name, name_quote) = if (contact && business) || someone_else {
            Default::default()
        } else if kind == "phone" {
            subject.filter(own_details).unwrap_or_default()
        } else {
            subject.unwrap_or_default()
        };
        facts.push(json!({"kind":kind,"label":label,"value":value,"quote":quote,"regions":regions,"subject":name,"subject_quote":name_quote,"document_date":"","relationship":null}));
        covered.insert(i);
    }
}
