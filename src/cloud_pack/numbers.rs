//! Private numbers: bank account and payment card numbers, nothing else.
//! Values read from the run's documents are replaced first, ignoring spaces,
//! punctuation, line breaks and the script digits are written in; then IBANs,
//! card numbers, the number just after a word naming a bank account, and the
//! end of a card or account number. Identity, phone and other numbers, email
//! and street addresses, usernames, links, file paths and map positions are
//! sent as written, and a date, a time or an amount is never touched.
//! `problems` scans for what the filter missed, in tests only.
use std::collections::BTreeMap;
use std::ops::{Range, RangeInclusive};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Bank,
    Card,
}
impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Bank => "BANK",
            Kind::Card => "CARD",
        }
    }
}

/// An account number has this many digits or more.
const ACCOUNT_DIGITS: usize = 6;
/// Payment card numbers are 13 to 19 digits long.
const CARD_DIGITS: RangeInclusive<usize> = 13..=19;
/// A known value shorter than this is too short to find safely, and so too
/// short to identify anyone.
const KNOWN_SHORTEST: usize = 6;
const TAIL: &str = "(digits hidden)";

/// Month names and their short forms, lower case. Also used by the name filter.
pub(crate) const MONTH_WORDS: &[&str] = &[
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "jan",
    "feb",
    "mar",
    "apr",
    "jun",
    "jul",
    "aug",
    "sep",
    "sept",
    "oct",
    "nov",
    "dec",
];

/// Words naming a bank account, as lower-case words in a row. "Bank account"
/// is found by its second word. Not "IFSC": a branch's code is public.
const ACCOUNT_WORDS: &[&[&str]] = &[
    &["sort", "code"],
    &["ac", "no"],
    // "a/c"
    &["a", "c"],
    &["account"],
    &["acct"],
    &["acc"],
    &["iban"],
    // The Portuguese bank account number.
    &["nib"],
    &["routing"],
];
/// Words that may stand between an account word and its number: "A/C No.
/// 1234…", "Account number is 1234…".
const ACCOUNT_LINKS: &[&str] = &["no", "nr", "num", "number", "nos", "is"];
/// Words that make a long number on the same line a card's.
pub(crate) const CARD_WORDS: &[&str] = &[
    "card",
    "credit",
    "debit",
    "visa",
    "mastercard",
    "amex",
    "rupay",
    "maestro",
    "discover",
];
/// Where an account word's reach stops: a line's end, or the separators the
/// pack puts between items. A line holding only the account word carries it
/// to the next one, as a form's label sits above or beside its value.
const BOUNDARY: &[char] = &['\n', '|', ';'];
/// Signs before an amount, which is never an account number.
pub(crate) const CURRENCY: &[char] = &[
    '$', '€', '£', '¥', '₹', '₩', '₽', '₺', '₫', '₱', '₦', '₴', '₪', '¢', '₣', '₨', '￥', '＄',
    '￡', '৳', '₸', '₾', '₭', '₮',
];

#[derive(Default)]
pub(crate) struct Numbers {
    /// Every value hidden so far, normalized, with its label.
    labels: BTreeMap<String, String>,
    /// Known values, longest first.
    known: Vec<(String, String)>,
    counts: BTreeMap<&'static str, usize>,
    /// Label to a safe description, for known values only.
    pub(crate) legend: BTreeMap<String, String>,
    /// Label to the value as first written, for the owner's own legend on this
    /// Mac. Never part of the pack.
    pub(crate) values: BTreeMap<String, String>,
}

/// The value of a decimal digit in the scripts numbers are written in:
/// Latin, Arabic, the Indian scripts, Thai, Lao, Tibetan, Myanmar, Khmer,
/// Mongolian and full width.
fn digit_value(c: char) -> Option<u32> {
    const ZEROS: &[u32] = &[
        0x30, 0x660, 0x6F0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xE50,
        0xED0, 0xF20, 0x1040, 0x17E0, 0x1810, 0xFF10,
    ];
    let code = c as u32;
    ZEROS
        .iter()
        .find(|&&zero| (zero..zero + 10).contains(&code))
        .map(|zero| code - zero)
}
fn is_digit(c: char) -> bool {
    digit_value(c).is_some()
}
fn digits(text: &str) -> usize {
    text.chars().filter(|c| is_digit(*c)).count()
}
/// A char as values are compared: lower case, and a digit of any script as 0 to 9.
fn plain(c: char) -> impl Iterator<Item = char> {
    let digit = digit_value(c).and_then(|d| char::from_digit(d, 10));
    let lower = digit.is_none().then(|| c.to_lowercase());
    digit.into_iter().chain(lower.into_iter().flatten())
}
/// Letters and digits only, as `plain` gives them.
fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(plain)
        .collect()
}
fn word_start(chars: &[char], i: usize) -> bool {
    chars.get(i).is_some_and(|c| c.is_alphanumeric()) && (i == 0 || !chars[i - 1].is_alphanumeric())
}
fn word_end(chars: &[char], i: usize) -> usize {
    i + chars[i..]
        .iter()
        .take_while(|c| c.is_alphanumeric())
        .count()
}
fn lower_word(chars: &[char], i: usize) -> String {
    chars[i..word_end(chars, i)]
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect()
}
/// Whether a card can start with this digit: 2 to 6 for the card networks,
/// and 8 for some national ones.
fn card_start(digit: u32) -> bool {
    matches!(digit, 2..=6 | 8)
}

impl Numbers {
    /// A bank or card value read from the run. Too short to find safely means
    /// too short to identify anyone; such values are skipped, and so is a
    /// date read as a number.
    pub(crate) fn add_known(&mut self, kind: Kind, value: &str, description: &str) {
        let written = value.trim().to_owned();
        let prepared = prepare(&written);
        let chars: Vec<char> = prepared.chars().collect();
        if !chars.is_empty() && date_at(&chars, 0) == Some(chars.len()) {
            return;
        }
        let value = normalized(&prepared);
        if value.chars().count() < KNOWN_SHORTEST
            || digits(&value) < 4
            || self.labels.contains_key(&value)
        {
            return;
        }
        let label = self.next(kind);
        self.values.insert(label.clone(), written);
        self.legend.insert(label.clone(), description.to_owned());
        self.labels.insert(value.clone(), label.clone());
        self.known.push((value, label));
        self.known
            .sort_by(|a, b| (b.0.chars().count(), &a.0).cmp(&(a.0.chars().count(), &b.0)));
    }
    fn next(&mut self, kind: Kind) -> String {
        let count = self.counts.entry(kind.prefix()).or_default();
        *count += 1;
        format!("{}-{:02}", kind.prefix(), count)
    }
    fn label(&mut self, kind: Kind, value: &str) -> String {
        let key = normalized(value);
        if let Some(label) = self.labels.get(&key) {
            return label.clone();
        }
        let label = self.next(kind);
        self.labels.insert(key, label.clone());
        self.values.insert(label.clone(), value.trim().to_owned());
        label
    }

    /// One pass is enough: no step makes a shape an earlier step hides, and
    /// the labels' own digits start no number.
    pub(crate) fn filter(&mut self, text: &str) -> String {
        let text = self.replace_known(&prepare(text));
        let text = self.replace(&text, |c| tagged(spans(c, iban_at), Kind::Bank));
        let text = self.replace(&text, |c| tagged(spans(c, card_at), Kind::Card));
        let text = replace_tails(&text);
        self.replace(&text, |c| tagged(after_account_words(c), Kind::Bank))
    }

    /// Each value `find` gives, replaced by its label.
    fn replace(
        &mut self,
        text: &str,
        find: impl Fn(&[char]) -> Vec<(usize, usize, Kind)>,
    ) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut copied = 0;
        for (start, end, kind) in find(&chars) {
            out.extend(&chars[copied..start]);
            let value: String = chars[start..end].iter().collect();
            let label = self.label(kind, &value);
            out.push_str(&padded(
                &label,
                start.checked_sub(1).map(|b| chars[b]),
                chars.get(end).copied(),
            ));
            copied = end;
        }
        out.extend(&chars[copied..]);
        out
    }

    fn replace_known(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let mut whole = normalized(&text);
        for (value, label) in &self.known {
            if !whole.contains(value.as_str()) {
                continue;
            }
            let target: Vec<char> = value.chars().collect();
            while let Some(range) = Spread::new(&text).find(&target) {
                let label = padded(
                    label,
                    text[..range.start].chars().next_back(),
                    text[range.end..].chars().next(),
                );
                text.replace_range(range, &label);
            }
            whole = normalized(&text);
        }
        text
    }

    /// What still looks like a bank account or card number in finished text,
    /// by line and kind, never the value. Tests only.
    #[cfg(test)]
    pub(crate) fn problems(&self, text: &str) -> Vec<String> {
        let mut problems = Vec::new();
        let whole = normalized(text);
        let spread = Spread::new(text);
        for (value, label) in &self.known {
            let target: Vec<char> = value.chars().collect();
            if whole.contains(value.as_str()) && spread.find(&target).is_some() {
                problems.push(format!("the value behind {label} is still in the pack"));
            }
        }
        let chars: Vec<char> = text.chars().collect();
        let line = |at: usize| chars[..at].iter().filter(|c| **c == '\n').count() + 1;
        let found = [
            (spans(&chars, iban_at), "a bank account number"),
            (spans(&chars, card_left_at), "a card number"),
            (after_account_words(&chars), "an account number"),
            (tails(&chars), "the end of a card or account number"),
        ];
        for (spans, what) in found {
            for (start, _) in spans {
                problems.push(format!("line {}: {what}", line(start)));
            }
        }
        problems
    }
}

/// A label with a space on each side that would otherwise touch a letter or
/// digit: "X BANK-01", not "XBANK-01".
fn padded(label: &str, before: Option<char>, after: Option<char>) -> String {
    let space = |c: Option<char>| {
        if c.is_some_and(char::is_alphanumeric) {
            " "
        } else {
            ""
        }
    };
    format!("{}{label}{}", space(before), space(after))
}

fn tagged(spans: Vec<(usize, usize)>, kind: Kind) -> Vec<(usize, usize, Kind)> {
    spans.into_iter().map(|(a, b)| (a, b, kind)).collect()
}

/// Where `find` matches, as char ranges: at the start of a word, or of digits
/// run on from letters ("Mia4111 1111 1111 1111"). A date or time is stepped
/// over whole, and so are the digits of the pack's own labels.
fn spans(chars: &[char], find: fn(&[char], usize) -> Option<usize>) -> Vec<(usize, usize)> {
    let mut found = vec![];
    let mut i = 0;
    while i < chars.len() {
        let after_letters = i > 0 && chars[i - 1].is_alphabetic() && is_digit(chars[i]);
        if word_start(chars, i) || after_letters {
            let skip = date_at(chars, i)
                .or_else(|| label_digits_at(chars, i).then(|| i + digit_run(chars, i)));
            if let Some(end) = skip {
                i = end;
                continue;
            }
            if let Some(end) = find(chars, i) {
                found.push((i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    found
}
fn digit_run(chars: &[char], at: usize) -> usize {
    chars
        .get(at..)
        .map_or(0, |rest| rest.iter().take_while(|c| is_digit(**c)).count())
}

/// The runs of digits of a number written in groups from `i`, each joined to
/// the last by one to three `joiners` (at most one line break), stopping
/// before a date or a time.
fn number_parts(chars: &[char], i: usize, joiners: &[char]) -> Vec<Range<usize>> {
    let mut parts = vec![];
    let mut start = i;
    loop {
        let end = start + digit_run(chars, start);
        parts.push(start..end);
        let gap = chars[end..]
            .iter()
            .take(3)
            .take_while(|c| joiners.contains(c))
            .count();
        let breaks = chars[end..end + gap].iter().filter(|c| **c == '\n').count();
        let next = end + gap;
        let run = digit_run(chars, next);
        let joined = gap > 0 && breaks <= 1 && run > 0 && !label_digits_at(chars, next);
        if !joined || date_at(chars, next).is_some_and(|e| e > next + run) {
            break;
        }
        start = next;
    }
    parts
}

/// A payment card number at `i`: 13 to 19 digits that pass the Luhn check
/// and start as a card does, written in groups ("4111 1111 1111 1111",
/// "3782 822463 10005", across one line break too) or with a word naming a
/// card on its line. Without its last groups if need be (a card number
/// followed by its expiry). A number run together with no card word, such as
/// an order number, is not one. Returns the end.
fn card_at(chars: &[char], i: usize) -> Option<usize> {
    card(chars, i, |start, end| card_word_on_line(chars, start, end))
}
/// The leak scan's card, for tests: the same, except that a number run
/// together needs its card word just before it ("Visa 4111…", "card no.
/// 4111…"). Lines in the pack can join texts filtered apart, so a card word
/// elsewhere on the line may belong to another text.
#[cfg(test)]
fn card_left_at(chars: &[char], i: usize) -> Option<usize> {
    card(chars, i, |start, _| card_word_before(chars, start))
}
fn card(chars: &[char], i: usize, worded: impl Fn(usize, usize) -> bool) -> Option<usize> {
    if !digit_value(chars[i]).is_some_and(card_start) {
        return None;
    }
    let parts = number_parts(chars, i, &[' ', '-', '\n']);
    (1..=parts.len()).rev().find_map(|n| {
        let end = parts[n - 1].end;
        let digits: Vec<u32> = chars[i..end]
            .iter()
            .filter_map(|c| digit_value(*c))
            .collect();
        let grouped = n >= 3 && parts[..n].iter().all(|p| (3..=6).contains(&p.len()));
        (CARD_DIGITS.contains(&digits.len()) && luhn(&digits) && (grouped || worded(i, end)))
            .then_some(end)
    })
}
fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(k, &d)| match (k % 2, d * 2) {
            (0, _) => d,
            (_, double) if double > 9 => double - 9,
            (_, double) => double,
        })
        .sum();
    sum.is_multiple_of(10)
}
/// A card word anywhere on the lines `start..end` touches.
fn card_word_on_line(chars: &[char], start: usize, end: usize) -> bool {
    let from = chars[..start]
        .iter()
        .rposition(|c| *c == '\n')
        .map_or(0, |p| p + 1);
    let to = chars[end..]
        .iter()
        .position(|c| *c == '\n')
        .map_or(chars.len(), |p| end + p);
    let line: String = chars[from..to]
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    line.split(|c: char| !c.is_alphanumeric())
        .any(|w| CARD_WORDS.contains(&w))
}
/// A card word just before `at`, with only "no", "number" and the like between.
#[cfg(test)]
fn card_word_before(chars: &[char], at: usize) -> bool {
    words_before(chars, at, 4)
        .into_iter()
        .find(|&w| !ACCOUNT_LINKS.contains(&lower_word(chars, w).as_str()))
        .is_some_and(|w| CARD_WORDS.contains(&lower_word(chars, w).as_str()))
}
/// The starts of up to `n` words before `at` on its line, nearest first.
fn words_before(chars: &[char], at: usize, n: usize) -> Vec<usize> {
    let mut starts = vec![];
    let mut k = at;
    while k > 0 && starts.len() < n {
        k -= 1;
        if BOUNDARY.contains(&chars[k]) {
            break;
        }
        if word_start(chars, k) {
            starts.push(k);
        }
    }
    starts
}

/// The number just after a word naming a bank account: "A/C No. 0012 3456
/// 7890", "Sort code 12-34-56", "Routing number 021000021", with only "no",
/// "number" and the like between, on the same line; or first on the next
/// line when the account word's line holds nothing else. A date or an amount
/// is never one. A value label already there ("account BANK-01") is that
/// number.
fn after_account_words(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = vec![];
    // Waiting for the number: whether the account word's line held nothing
    // else, so it may carry to the next line, and whether it has.
    let mut pending: Option<(bool, bool)> = None;
    let mut i = 0;
    while i < chars.len() {
        if BOUNDARY.contains(&chars[i]) {
            pending = pending
                .filter(|&(alone, carried)| alone && !carried)
                .map(|(alone, _)| (alone, true));
        }
        if !word_start(chars, i) {
            i += 1;
            continue;
        }
        if let Some((end, _)) = label_at(chars, i) {
            pending = None;
            i = end;
        } else if let Some(end) = account_word_at(chars, i) {
            let alone = words_before(chars, i, 1).is_empty();
            pending = Some((alone, false));
            i = end;
        } else if pending.is_some() {
            if ACCOUNT_LINKS.contains(&lower_word(chars, i).as_str()) {
                i = word_end(chars, i);
                continue;
            }
            pending = None;
            if let Some(end) = account_at(chars, i) {
                found.push((i, end));
                i = end;
            } else {
                i = word_end(chars, i);
            }
        } else {
            i = word_end(chars, i);
        }
    }
    found
}
/// A word naming a bank account at `i`: its end.
fn account_word_at(chars: &[char], i: usize) -> Option<usize> {
    let mut words: Vec<(String, usize)> = vec![];
    let mut k = i;
    while words.len() < 2 {
        let end = word_end(chars, k);
        if end == k {
            break;
        }
        words.push((lower_word(chars, k), end));
        // The words of a phrase are a space or a little punctuation apart.
        let gap = chars[end..]
            .iter()
            .take_while(|c| !c.is_alphanumeric() && !BOUNDARY.contains(c))
            .count();
        if !(1..=2).contains(&gap) {
            break;
        }
        k = end + gap;
    }
    ACCOUNT_WORDS.iter().find_map(|phrase| {
        let matched =
            phrase.len() <= words.len() && phrase.iter().zip(&words).all(|(p, (w, _))| p == w);
        matched.then(|| words[phrase.len() - 1].1)
    })
}
/// An account number at `i`: 6 digits or more, whole or in groups joined by
/// spaces or dashes ("0012 3456 7890", "12-34-56"), without a year last.
/// Never an amount: no decimal point or thousands separator inside or after
/// it, and no currency sign before it. Never a date. Returns the end.
fn account_at(chars: &[char], i: usize) -> Option<usize> {
    if !is_digit(chars[i])
        || date_at(chars, i).is_some_and(|end| end > i + digit_run(chars, i))
        || (i > 0 && CURRENCY.contains(&chars[i - 1]))
    {
        return None;
    }
    let mut parts = number_parts(chars, i, &[' ', '-']);
    while parts.len() > 1 && parts.last().is_some_and(|p| year(&chars[p.clone()])) {
        parts.pop();
    }
    let end = parts.last()?.end;
    let amount = matches!(chars.get(end), Some('.' | ','))
        && chars.get(end + 1).is_some_and(|c| is_digit(*c));
    let count = chars[i..end].iter().filter(|c| is_digit(**c)).count();
    (count >= ACCOUNT_DIGITS && !amount).then_some(end)
}

/// Whether a value read from a document is a whole card number: 13 to 19
/// digits, run together or in groups, passing the Luhn check and starting as
/// a card does.
pub(crate) fn card_shaped(value: &str) -> bool {
    let value = prepare(value);
    let digits: Vec<u32> = value.chars().filter_map(digit_value).collect();
    value
        .trim()
        .chars()
        .all(|c| is_digit(c) || matches!(c, ' ' | '-'))
        && CARD_DIGITS.contains(&digits.len())
        && digits.first().is_some_and(|d| card_start(*d))
        && luhn(&digits)
}
/// Whether a value read from a document is a whole account number: an IBAN,
/// or 6 digits or more, run together or in groups joined by spaces or dashes.
pub(crate) fn account_shaped(value: &str) -> bool {
    let value = prepare(value);
    let value = value.trim();
    let chars: Vec<char> = value.chars().collect();
    iban_at(&chars, 0) == Some(chars.len())
        || (chars.iter().all(|c| is_digit(*c) || matches!(c, ' ' | '-'))
            && digits(value) >= ACCOUNT_DIGITS)
}

/// A whole word that is a day's date: "16/06/1984", "16.06.84", "2019-05-12".
pub(crate) fn day_date(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    date_at(&chars, 0) == Some(chars.len())
        && chars
            .iter()
            .filter(|c| matches!(c, '.' | '/' | '-'))
            .count()
            == 2
}

/// A date or a time at `i`, at a word start: its end. Never hidden.
/// "2019-05-12", "12.05.2019", "12/5/19", "2019-05", "05/2019", "2008-2010",
/// "2019", "12 Oct 2019", "12-Oct-19", "12OCT2019", "12.CT.2019" (a month
/// misread), "10:30", "10.30", "10:30:15".
fn date_at(chars: &[char], i: usize) -> Option<usize> {
    if !word_start(chars, i) {
        return None;
    }
    let run = |at: usize| {
        chars.get(at..).map_or(0, |rest| {
            rest.iter().take_while(|c| c.is_ascii_digit()).count()
        })
    };
    let value = |at: usize, n: usize| {
        chars[at..at + n]
            .iter()
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    };
    let is_year = |at: usize, n: usize| year(&chars[at..at + n]);
    let sep = |at: usize| matches!(chars.get(at), Some('.' | '/' | '-'));
    let a = run(i);
    if a == 0 {
        return None;
    }
    let av = value(i, a);
    let day_or_month = (1..=2).contains(&a);
    if sep(i + a) {
        let j = i + a + 1;
        let b = run(j);
        if b > 0 {
            let bv = value(j, b);
            if sep(j + b) {
                let k = j + b + 1;
                let c = run(k);
                if c > 0 {
                    let cv = value(k, c);
                    let ymd = is_year(i, a)
                        && (1..=2).contains(&b)
                        && (1..=12).contains(&bv)
                        && (1..=2).contains(&c)
                        && (1..=31).contains(&cv);
                    let dmy = day_or_month
                        && (1..=2).contains(&b)
                        && (c == 2 || is_year(k, c))
                        && (1..=31).contains(&av)
                        && (1..=31).contains(&bv)
                        && (av <= 12 || bv <= 12);
                    if ymd || dmy {
                        return Some(k + c);
                    }
                }
            }
            let year_month = is_year(i, a) && b == 2 && (1..=12).contains(&bv);
            let month_year = day_or_month && (1..=12).contains(&av) && is_year(j, b);
            let years = is_year(i, a) && is_year(j, b);
            if year_month || month_year || years {
                return Some(j + b);
            }
        }
    }
    if day_or_month
        && (1..=31).contains(&av)
        && let Some(end) = month_date_end(chars, i + a)
    {
        return Some(end);
    }
    if day_or_month && av <= 24 && matches!(chars.get(i + a), Some(':' | '.')) {
        let j = i + a + 1;
        if run(j) == 2 && value(j, 2) <= 59 {
            let mut end = j + 2;
            if matches!(chars.get(end), Some(':' | '.'))
                && run(end + 1) == 2
                && value(end + 1, 2) <= 59
            {
                end += 3;
            }
            return Some(end);
        }
    }
    is_year(i, a).then_some(i + a)
}
/// After a day ending at `at`: a month's name or a misread one, then a year.
/// "12 Oct 2019", "12-Oct-19", "12.CT.2019"; run together only with a real
/// month ("12OCT2019"). The end.
fn month_date_end(chars: &[char], at: usize) -> Option<usize> {
    let sep = |k: usize| matches!(chars.get(k), Some('.' | '/' | '-' | ' '));
    let before = sep(at);
    let mut k = at + usize::from(before);
    let letters = chars[k..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    if !(2..=9).contains(&letters) {
        return None;
    }
    let word = chars[k..k + letters]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    k += letters;
    let after = sep(k);
    k += usize::from(after);
    let year = chars[k..].iter().take_while(|c| c.is_ascii_digit()).count();
    let month = MONTH_WORDS.contains(&word.as_str());
    ((year == 2 || year == 4) && (month || (before && after))).then_some(k + year)
}
fn year(part: &[char]) -> bool {
    part.len() == 4
        && part.iter().all(char::is_ascii_digit)
        && matches!(part[..2], ['1', '9'] | ['2', '0'])
}

/// Two capital letters and two digits at a word start, then 11 to 30 more
/// capitals and digits, run together or in groups of four with one space;
/// at least eight digits in all. Returns the end.
fn iban_at(chars: &[char], i: usize) -> Option<usize> {
    let code = |c: &char| c.is_ascii_alphanumeric();
    let start = chars.get(i..i + 4)?;
    let country = start[..2].iter().all(char::is_ascii_uppercase)
        || start[..2].iter().all(char::is_ascii_lowercase);
    if (i > 0 && chars[i - 1].is_alphanumeric())
        || !country
        || !start[2..].iter().all(char::is_ascii_digit)
    {
        return None;
    }
    let gap = |at: usize| match chars.get(at) {
        Some(' ') if chars.get(at + 1) == Some(&' ') => 2,
        Some(' ' | '-') => 1,
        _ => 0,
    };
    let run = |from: usize| chars[from..].iter().take_while(|c| code(c)).count();
    let whole_word = |end: usize| chars.get(end).is_none_or(|c| !c.is_alphanumeric());
    let first = run(i);
    let (end, length) = if first == 4 {
        // Grouped: each later group four long, the last one to four.
        let (mut end, mut length) = (i + 4, 4);
        while gap(end) > 0 && length < 34 {
            let skip = gap(end);
            let group = run(end + skip);
            if !(1..=4).contains(&group) || !whole_word(end + skip + group) {
                break;
            }
            end += skip + group;
            length += group;
            if group < 4 {
                break;
            }
        }
        (end, length)
    } else {
        (i + first, first)
    };
    let digits = chars[i..end].iter().filter(|c| c.is_ascii_digit()).count();
    ((15..=34).contains(&length) && digits >= 8 && whole_word(end)).then_some(end)
}

/// Letters and digits of a text, as `plain` gives them, each with the char it
/// came from, so a value is found across spaces, punctuation and line breaks.
struct Spread {
    chars: Vec<(usize, char)>,
    view: Vec<(char, usize)>,
}
impl Spread {
    fn new(text: &str) -> Self {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut view = Vec::new();
        for (i, &(_, c)) in chars.iter().enumerate() {
            if c.is_alphanumeric() {
                view.extend(plain(c).map(|l| (l, i)));
            }
        }
        Spread { chars, view }
    }
    /// Byte range of `target`, so "1234 5678\n9012" finds "123456789012".
    /// Found inside longer words too: a value glued to a neighbouring word in
    /// photo text is still that value. Never inside a longer number: "12" is
    /// not in "120".
    fn find(&self, target: &[char]) -> Option<Range<usize>> {
        if target.is_empty() || self.view.len() < target.len() {
            return None;
        }
        let digit_at = |at: usize| self.chars.get(at).is_some_and(|&(_, c)| is_digit(c));
        'start: for k in 0..=self.view.len() - target.len() {
            for (j, t) in target.iter().enumerate() {
                if self.view[k + j].0 != *t {
                    continue 'start;
                }
            }
            let first = self.view[k].1;
            let last = self.view[k + target.len() - 1].1;
            if (is_digit(target[0]) && first > 0 && digit_at(first - 1))
                || (is_digit(target[target.len() - 1]) && digit_at(last + 1))
            {
                continue;
            }
            let end = self.chars[last].0 + self.chars[last].1.len_utf8();
            return Some(self.chars[first].0..end);
        }
        None
    }
}

/// The pack's label prefixes: values, then people and findings.
const PREFIXES: &[&str] = &["BANK", "CARD", "P", "F"];
/// One of the pack's own labels at `i` ("BANK-01", "P-03", "F-12"): its end,
/// and whether it stands for a hidden value. People labels reach four digits
/// on a large library (P-2084), the rest three.
pub(crate) fn label_at(chars: &[char], i: usize) -> Option<(usize, bool)> {
    let dash = i + chars[i..]
        .iter()
        .take_while(|c| c.is_ascii_uppercase())
        .count();
    if chars.get(dash) != Some(&'-') {
        return None;
    }
    let prefix: String = chars[i..dash].iter().collect();
    let digits = chars[dash + 1..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    let end = dash + 1 + digits;
    let width = if prefix == "P" { 2..=4 } else { 2..=3 };
    let label = PREFIXES.contains(&prefix.as_str())
        && width.contains(&digits)
        && !chars.get(end).is_some_and(|c| c.is_alphanumeric());
    label.then_some((end, matches!(prefix.as_str(), "BANK" | "CARD")))
}
/// Whether `i` starts the digits of a label such as "BANK-02".
fn label_digits_at(chars: &[char], i: usize) -> bool {
    if i < 2 || chars[i - 1] != '-' {
        return false;
    }
    let mut start = i - 1;
    while start > 0 && chars[start - 1].is_ascii_uppercase() {
        start -= 1;
    }
    start < i - 1 && label_at(chars, start).is_some()
}

/// One spelling for characters that look alike or hide: odd spaces and
/// dashes, full-width forms, invisible characters and loose accents. The
/// rules then see what a reader sees.
pub(crate) fn prepare(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\u{AD}'
            | '\u{200B}'
            | '\u{2060}'
            | '\u{FEFF}'
            | '\u{180E}'
            | '\u{300}'..='\u{36F}' => {}
            '\n' => out.push('\n'),
            c if c.is_whitespace() => out.push(' '),
            '\u{2010}'..='\u{2013}' | '\u{2212}' | '\u{FE58}' | '\u{FE63}' => out.push('-'),
            '\u{2032}' => out.push('\''),
            '\u{2033}' => out.push('"'),
            '\u{FF01}'..='\u{FF5E}' => out.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)),
            _ => out.push(c),
        }
    }
    out
}

/// Words before the last digits of a card or account, longest first.
const TAIL_MARKERS: &[&str] = &[
    "last four digits",
    "last 4 digits",
    "last four",
    "last 4",
    "ending in",
    "ending",
    "ends in",
    "ends with",
];
/// The last digits of a card or account: "card ending 1234", "Visa ends in
/// 1234" (a card or account word at most three words before), "**** 1234",
/// "XXXX-1234". A year or a date there stays ("season ending 2019"), and so
/// does a tail with no card or account word ("offer ends in 45 minutes").
fn replace_tails(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut copied = 0;
    for (start, end) in tails(&chars) {
        out.extend(&chars[copied..start]);
        out.push_str(TAIL);
        copied = end;
    }
    out.extend(&chars[copied..]);
    out
}
/// The digits `replace_tails` hides.
fn tails(chars: &[char]) -> Vec<(usize, usize)> {
    let mut found = vec![];
    let mut i = 0;
    while i < chars.len() {
        let tail = marked_tail(chars, i).or_else(|| masked_tail(chars, i));
        match tail {
            Some((start, end)) => {
                found.push((start, end));
                i = end;
            }
            None => i += 1,
        }
    }
    found
}
/// Two to six digits ending at a word's end, not a date: the end.
fn tail_digits(chars: &[char], at: usize) -> Option<usize> {
    let n = chars[at..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    let end = at + n;
    ((2..=6).contains(&n)
        && !chars.get(end).is_some_and(|c| c.is_alphanumeric())
        && date_at(chars, at).is_none())
    .then_some(end)
}
/// "card ending 1234" at `i`: the digits' range.
fn marked_tail(chars: &[char], i: usize) -> Option<(usize, usize)> {
    if !word_start(chars, i) {
        return None;
    }
    let rest: String = chars[i..chars.len().min(i + 24)]
        .iter()
        .flat_map(|c| c.to_lowercase())
        .collect();
    let marker = TAIL_MARKERS.iter().find(|m| {
        rest.starts_with(*m)
            && !rest[m.len()..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
    })?;
    let mut at = i + marker.chars().count();
    while matches!(chars.get(at), Some(' ' | ':' | '#')) {
        at += 1;
    }
    let end = tail_digits(chars, at)?;
    let named = words_before(chars, i, 3).into_iter().any(|w| {
        CARD_WORDS.contains(&lower_word(chars, w).as_str()) || account_word_at(chars, w).is_some()
    });
    named.then_some((at, end))
}
fn mask_char(c: char) -> bool {
    matches!(c, '*' | '•' | '·' | '…' | 'x' | 'X' | '#')
}
/// "**** 1234" or "XXXX-1234" at `i`: the digits' range.
fn masked_tail(chars: &[char], i: usize) -> Option<(usize, usize)> {
    if !mask_char(chars[i]) || (i > 0 && chars[i - 1].is_alphanumeric()) {
        return None;
    }
    let mut j = i;
    let mut masks = 0;
    while j < chars.len() && (mask_char(chars[j]) || (masks > 0 && matches!(chars[j], ' ' | '-'))) {
        masks += usize::from(mask_char(chars[j]));
        j += 1;
    }
    let only_x = chars[i..j]
        .iter()
        .all(|c| matches!(c, 'x' | 'X' | ' ' | '-'));
    let enough = if only_x { masks >= 3 } else { masks >= 2 };
    let end = tail_digits(chars, j).filter(|_| enough)?;
    Some((j, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(text: &str) -> String {
        Numbers::default().filter(text)
    }
    fn kept(text: &str) {
        assert_eq!(filtered(text), prepare(text), "{text:?}");
    }
    /// No digit is left outside a label, and the final check passes.
    fn hidden(text: &str) {
        let out = filtered(text);
        let chars: Vec<char> = out.chars().collect();
        let (mut i, mut left) = (0, 0);
        while i < chars.len() {
            if let Some((end, _)) = label_at(&chars, i).filter(|_| word_start(&chars, i)) {
                i = end;
                continue;
            }
            left += usize::from(is_digit(chars[i]));
            i += 1;
        }
        assert_eq!(left, 0, "{text:?} became {out:?}");
        assert!(Numbers::default().problems(&out).is_empty(), "{out:?}");
    }

    #[test]
    fn identity_phone_order_and_other_numbers_addresses_and_links_pass() {
        for text in [
            "call 07700 900461 or +44 7700 900123",
            "Call 0044 7700 900122",
            "Tel (555) 010-0199, mobile 555-0142",
            "write to a.b-c@mail.example.org",
            "Dinner at home, flat 12 Rua Nova",
            "221B Baker Street",
            "Rua das Flores, 12, Vila Nova",
            "Follow @rina_f92 and @ilsa.ferreira",
            "see https://example.org/u/rina?id=98 or www.cafe.example/menu",
            "Order 1234 5678 9012 3456 shipped",
            "Order 5555555555554444 arrived",
            "Booking ref ABX4421 7Q, invoice 2023-00123",
            "Passport N1234567, PAN: ABCDE1234F, SSN 123-45-6789",
            "NI number QQ 12 34 56 C, Aadhaar १२३४ ५६७८ ९०१२",
            "Voter ID card XYZ1234567",
            "IFSC code SBIN0001234",
            "Bank transfer of 1.250.000,00",
            "Account balance 125000 and account no. 1,250,000.00",
            "Account: €1250000",
            "Offer ends in 45 minutes; season ending 2019",
            "ENDING: 4242",
            "Lat 41.150 Long -8.610, 41.15000, -8.61000",
            "Saved to /Users/someone/Pictures/IMG_0042.jpg",
            "Gate 12 at 10:30, Platform 4, Table 4",
            "friends in 42 cities, pending 4242 items",
        ] {
            kept(text);
        }
    }

    #[test]
    fn dates_and_times_are_never_hidden() {
        for text in [
            "2019-05-12",
            "12/05/2019",
            "12.05.2019",
            "2008-2010",
            "2008–2010",
            "2019-05-12 10:30",
            "2023-05",
            "05/2019",
            "1 May 2019",
            "12 Oct 2019",
            "12-Oct-19",
            "Card issued 12.CT.2019 10.30",
            "Card valid 12OCT2019 to 11OCT2029",
            "Account opened 2019-05-12 10:30:15",
            "Account 2019",
            "Season ending 2019; offer ends in 2025",
            "card ending 12.05.2019",
            "XXXX 2019",
            "2019-05-12 2019-05-13 2019-05-14",
            "2015 2016 2017 2018 2019",
            "4 Mar 2021 (12 photos)",
            "€45,000",
            "6,255 photos",
            "3.4 kg",
            "the 1990s",
            "P-03 and BANK-01",
            "S001",
            "with P-2084 and P-12",
        ] {
            kept(text);
        }
        let mut numbers = Numbers::default();
        numbers.add_known(Kind::Bank, "2019-05-12", "a date read as an account");
        assert_eq!(numbers.filter("on 2019-05-12"), "on 2019-05-12");
    }

    #[test]
    fn cards_ibans_and_account_numbers_are_hidden() {
        for text in [
            "4111 1111 1111 1111",
            "Card 4111-1111-1111-1111",
            "card ４１１１ １１１１ １１１１ １１１１",
            "Amex 3782 822463 10005",
            "His card 5555555555554444",
            "Visa: 4000056655665556",
            "Card 4111 - 1111 - 1111 - 1111",
            "4111 1111 1111 2002",
            "4111 1111 1111\n1111",
            "GB82WEST12345698765432",
            "IBAN GB29 NWBK 6016 1331 9268 19",
            "A/C No. 0012 3456 7890",
            "Acc No 12345678",
            "NIB 0002 0123 12345678901 54",
            "Sort code 12-34-56, account 12345678",
            "Routing number 021000021",
            "Account number is 12345678.",
            "card ending 4242",
            "Visa ends in 4242",
            "XXXX XXXX XXXX 1234",
            "**** 5678",
        ] {
            hidden(text);
        }
        // A card number with its expiry after it.
        assert_eq!(
            filtered("Card 4111 1111 1111 1111 09/27"),
            "Card CARD-01 09/27"
        );
        // A line holding only the account word carries it to the next value.
        assert_eq!(filtered("A/C No.\n12345678"), "A/C No.\nBANK-01");
        assert_eq!(filtered("A/C No. | 12345678"), "A/C No. | BANK-01");
        kept("Account opened\n12345678");
        kept("Statement for account\n12345678");
    }

    #[test]
    fn an_account_number_comes_right_after_its_word() {
        // Only "no", "number" and the like may stand between.
        kept("Account holder named 12345678");
        kept("Account\n\n12345678");
        // Filtering again changes nothing, and the final check agrees.
        let mut numbers = Numbers::default();
        let once = numbers.filter("account 1234567 2019, card 4111111111111111");
        assert_eq!(once, "account BANK-01 2019, card CARD-01");
        assert_eq!(numbers.filter(&once), once);
        assert!(numbers.problems(&once).is_empty());
        // The same value, the same label.
        assert_eq!(
            numbers.filter("acct 12 34 56 7; Account no 1234567"),
            "acct BANK-01; Account no BANK-01"
        );
    }

    #[test]
    fn card_tails_need_their_word() {
        assert_eq!(
            filtered("Visa ending 4242."),
            "Visa ending (digits hidden)."
        );
        assert_eq!(
            filtered("card number ends in 4242"),
            "card number ends in (digits hidden)"
        );
        assert_eq!(filtered("A/c ending: 4242"), "A/c ending: (digits hidden)");
        // Lower case that keeps every char in place, whatever the script.
        assert_eq!(
            filtered("İstanbul card ending 4242"),
            "İstanbul card ending (digits hidden)"
        );
    }

    #[test]
    fn known_values_are_found_across_spaces_punctuation_scripts_and_lines() {
        let mut numbers = Numbers::default();
        numbers.add_known(
            Kind::Bank,
            "0012-3456-7890",
            "bank account number, on a document photographed in 2021",
        );
        numbers.add_known(Kind::Card, "４１１１ １１１１ １１１１ １１１１", "card");
        let out = numbers.filter("acct 00 1234\n567890; paid with 4111111111111111 again");
        assert_eq!(out, "acct BANK-01; paid with CARD-01 again");
        assert_eq!(
            numbers.legend["BANK-01"],
            "bank account number, on a document photographed in 2021"
        );
        assert!(numbers.problems(&out).is_empty());
        // Glued to another word, it is still the value, and its label stands apart.
        assert_eq!(numbers.filter("ref001234567890x"), "ref BANK-01 x");
        // Never inside a longer number.
        assert_eq!(numbers.filter("Flat 0012345678901"), "Flat 0012345678901");
        assert!(numbers.problems("Flat 0012345678901").is_empty());
    }

    #[test]
    fn a_grouped_or_run_together_iban_is_one_bank_label() {
        assert_eq!(
            filtered("IBAN GB29 NWBK 6016 1331 9268 19, then"),
            "IBAN BANK-01, then"
        );
        assert_eq!(filtered("NL91ABNA0417164300."), "BANK-01.");
        assert_eq!(
            filtered("DE89 3704 0044 0532 0130 00 and more"),
            "BANK-01 and more"
        );
        kept("Room AB12 CDEF");
    }

    #[test]
    fn punctuation_runs_pass_through() {
        for text in ["Wait... what -- / ok", "...", "--", "/", "a.-/b", "— · …"] {
            kept(text);
        }
    }

    #[test]
    fn the_final_check_finds_what_survived() {
        let mut numbers = Numbers::default();
        numbers.add_known(Kind::Bank, "123456", "bank account number");
        let problems = numbers.problems(
            "card 4000056655665556\npay NL91ABNA0417164300\nAccount No 12345678\nVisa ending 4242\nseen 12 34 56",
        );
        for kind in [
            "line 1: a card number",
            "line 2: a bank account number",
            "line 3: an account number",
            "line 4: the end of a card or account number",
            "the value behind BANK-01",
        ] {
            assert!(
                problems.iter().any(|p| p.contains(kind)),
                "{kind}: {problems:?}"
            );
        }
        // Grouped cards are found across a line break.
        assert_eq!(
            Numbers::default().problems("ok\n4111 1111 1111\n1111"),
            ["line 2: a card number"]
        );
        // A card word elsewhere on a line may belong to another text.
        assert!(
            Numbers::default()
                .problems("Paid by card | Order 5555555555554444")
                .is_empty()
        );
        // Phones, emails, addresses, links, IDs and dates are no problem.
        assert!(
            numbers
                .problems(
                    "call 07700 900461, x@y.example, flat 12, https://example.org/a/b, 2019-05-12, Passport N1234567"
                )
                .is_empty()
        );
    }

    #[test]
    fn document_values_are_masked_only_when_shaped_like_one() {
        assert!(card_shaped("4111 1111 1111 1111") && card_shaped("4111-1111-1111-1111"));
        assert!(!card_shaped("1234 5678 9012") && !card_shaped("XXXX XXXX XXXX 1234"));
        assert!(account_shaped("0012-3456-7890") && account_shaped("GB29 NWBK 6016 1331 9268 19"));
        assert!(!account_shaped("ABCDE1234F") && !account_shaped("1.250.000,00"));
        assert!(day_date("16/06/1984") && day_date("2019-05-12") && !day_date("2019"));
    }
}
