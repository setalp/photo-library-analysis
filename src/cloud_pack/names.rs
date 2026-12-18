//! Hidden names: those of possible children. Each is replaced by word, in
//! any case and script, alone or joined to others ("@miaferreira"); everyone
//! else's name is sent as written. `problems` scans for what the filter missed,
//! in tests only.
use std::collections::{BTreeMap, BTreeSet};

/// Said of a word shared by several people, so a fact never lands on the wrong one.
pub(crate) const UNCLEAR: &str = "P-00";

/// One person's names. `label` is None for a name sent as written.
pub(crate) struct NamedPerson {
    pub(crate) names: Vec<String>,
    pub(crate) label: Option<String>,
}

/// Given names that are also ordinary words. Replaced everywhere; a line of
/// photo text holding one is dropped instead, since "May 2019" or "will do"
/// would otherwise read as a person.
const COMMON: &[&str] = &[
    "april", "may", "june", "july", "august", "summer", "autumn", "winter", "dawn", "faith",
    "hope", "grace", "joy", "rose", "lily", "daisy", "ivy", "holly", "ruby", "pearl", "amber",
    "iris", "violet", "jade", "sky", "rain", "star", "sunny", "honey", "angel", "will", "bill",
    "mark", "pat", "sue", "art", "bob", "jack", "frank", "rich", "chase", "hunter", "mason",
    "miles", "rock", "stone", "ray", "gene", "guy", "wade", "drew", "grant", "lane", "dean",
    "earl", "king", "prince", "page", "sage", "nick", "max", "don", "victor", "sunday", "asha",
    "raja", "rani", "sona", "heera", "moti",
];

/// Ordinary words that cannot identify anyone alone, often read off documents
/// as if they were names ("VALID ONLY"). Not replaced on their own; a full
/// name holding one is still replaced whole.
const STOP: &[&str] = &[
    "the",
    "a",
    "an",
    "and",
    "or",
    "of",
    "to",
    "in",
    "on",
    "at",
    "for",
    "with",
    "by",
    "from",
    "as",
    "is",
    "was",
    "are",
    "be",
    "been",
    "it",
    "its",
    "this",
    "that",
    "these",
    "those",
    "there",
    "here",
    "where",
    "when",
    "what",
    "which",
    "who",
    "only",
    "one",
    "two",
    "three",
    "four",
    "five",
    "day",
    "days",
    "you",
    "your",
    "yours",
    "me",
    "my",
    "we",
    "us",
    "our",
    "they",
    "them",
    "their",
    "he",
    "him",
    "his",
    "she",
    "her",
    "not",
    "no",
    "yes",
    "so",
    "if",
    "but",
    "all",
    "any",
    "some",
    "more",
    "most",
    "other",
    "same",
    "such",
    "than",
    "then",
    "too",
    "very",
    "can",
    "just",
    "also",
    "into",
    "over",
    "after",
    "before",
    "about",
    "up",
    "down",
    "out",
    "off",
    "new",
    "old",
    "first",
    "last",
    "next",
    "own",
    "per",
    "via",
    "de",
    "da",
    "la",
    "le",
    "el",
    "del",
    "van",
    "von",
    "der",
    "den",
    "du",
    "di",
    "dos",
    "das",
    "do",
    "al",
    "bin",
    "ibn",
    "mr",
    "mrs",
    "ms",
    "miss",
    "dr",
    "sir",
    "photo",
    "photos",
    "seen",
    "treat",
    "hints",
    "hint",
    "often",
    "role",
    "guessed",
    "yet",
    "taken",
    "between",
    "probably",
    "documents",
    "document",
    "name",
    "names",
    "trip",
    "people",
    "places",
    "work",
    "travel",
    "dates",
    "date",
    "valid",
    "signature",
    "birth",
    "male",
    "female",
    "number",
    "issued",
    "expiry",
    "holder",
    "total",
    "receipt",
    "ticket",
    "family",
    "friend",
    "friends",
    "home",
    "near",
    "unknown",
    "someone",
    "person",
    "owner",
    "team",
    "group",
];

pub(crate) struct Names {
    /// Names sent as written that hold a hidden word, folded word by word,
    /// longest first: shielded whole, so the hidden word inside stays.
    keep: Vec<Vec<String>>,
    /// Full names to replace, longest first.
    full: Vec<(Vec<String>, String)>,
    /// Single words to replace.
    words: BTreeMap<String, String>,
    /// Names in scripts written without spaces, matched inside text.
    unspaced: Vec<(String, String)>,
}

/// Lower case without accents, so "José", "JOSE" and "Jose\u{301}" are one
/// word, as are "Aslı" and "Asli", "Strauß" and "Strauss", "Hương" and "Huong".
/// Cyrillic and Greek letters that look Latin fold to Latin ("Rіna" with a
/// Cyrillic і); both sides fold alike, so names in those scripts still match.
pub(crate) fn fold(word: &str) -> String {
    const FROM: &str = "àáâãäåāăąǎçćĉċčďđðḍèéêëēĕėęěǝĝğġģĥħḥìíîïĩīĭįıǐĵķĺļľŀłṁṃñńņňṅṇòóôõöøōŏőǒơŕŗřṛśŝşšșṣţťŧțṭùúûüũūŭůűųǔưŵýÿŷźżžẓаеорсухіјѕԁһӏοικνρτυχαε";
    const TO: &str = "aaaaaaaaaacccccddddeeeeeeeeeegggghhhiiiiiiiiiijklllllmmnnnnnnooooooooooorrrrsssssstttttuuuuuuuuuuuuwyyyzzzzaeopcyxijsdhloikvptuxae";
    let mut out = String::with_capacity(word.len());
    for c in word.chars().flat_map(char::to_lowercase) {
        match c {
            '\u{300}'..='\u{36F}'
            | '\u{AD}'
            | '\u{200B}'..='\u{200D}'
            | '\u{2060}'
            | '\u{FEFF}' => {}
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            // Vietnamese letters with tone marks.
            '\u{1EA0}'..='\u{1EB7}' => out.push('a'),
            '\u{1EB8}'..='\u{1EC7}' => out.push('e'),
            '\u{1EC8}'..='\u{1ECB}' => out.push('i'),
            '\u{1ECC}'..='\u{1EE3}' => out.push('o'),
            '\u{1EE4}'..='\u{1EF1}' => out.push('u'),
            '\u{1EF2}'..='\u{1EF9}' => out.push('y'),
            c => out.push(
                FROM.chars()
                    .position(|f| f == c)
                    .and_then(|i| TO.chars().nth(i))
                    .unwrap_or(c),
            ),
        }
    }
    out
}
/// A letter, a digit, or a mark inside a word that is neither: a virama or
/// nukta in the Indian scripts ("लक्ष्मी" is one word), a tone mark in Thai or
/// Lao, a stacking mark in Tibetan, Myanmar or Khmer, and the joiners those
/// scripts use.
pub(crate) fn name_char(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c,
            '\u{093C}' | '\u{094D}' | '\u{0951}'..='\u{0954}' | '\u{09BC}' | '\u{09CD}' | '\u{0A3C}'
            | '\u{0A4D}' | '\u{0ABC}' | '\u{0ACD}' | '\u{0B3C}' | '\u{0B4D}' | '\u{0BCD}' | '\u{0C3C}'
            | '\u{0C4D}' | '\u{0CBC}' | '\u{0CCD}' | '\u{0D3B}' | '\u{0D3C}' | '\u{0D4D}' | '\u{0DCA}'
            | '\u{0E47}'..='\u{0E4E}' | '\u{0EC8}'..='\u{0ECE}' | '\u{0F18}' | '\u{0F19}' | '\u{0F35}'
            | '\u{0F37}' | '\u{0F39}' | '\u{0F82}'..='\u{0F87}' | '\u{1037}' | '\u{1039}' | '\u{103A}'
            | '\u{17C9}'..='\u{17D3}' | '\u{17DD}' | '\u{200C}' | '\u{200D}')
}
fn words_of(name: &str) -> Vec<String> {
    super::numbers::prepare(name)
        .split(|c: char| !name_char(c))
        .filter(|w| w.chars().count() >= 2 || unspaced(w))
        .map(fold)
        .collect()
}
/// Scripts written without spaces between words.
fn unspaced(word: &str) -> bool {
    word.chars()
        .any(|c| east_asian(c) || matches!(c as u32, 0x0E00..=0x0E7F))
}
/// Chinese, Japanese and Korean letters.
fn east_asian(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}
/// The given name inside a name written without spaces, which people use
/// alone ("小明" for 王小明, "민수" for 김민수, "太郎" for 山田太郎).
fn given_parts(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    if !chars.iter().all(|c| east_asian(*c)) {
        return vec![];
    }
    match chars.len() {
        3 => vec![chars[1..].iter().collect()],
        4 => vec![chars[..2].iter().collect(), chars[2..].iter().collect()],
        _ => vec![],
    }
}
/// Other spellings people use: "Djordje" for Đorđe, "Dsouza" for D'Souza.
fn spellings(name: &str) -> Vec<String> {
    let mut out = vec![name.to_owned()];
    if name.contains(['đ', 'Đ']) {
        out.push(name.replace('đ', "dj").replace('Đ', "Dj"));
    }
    if name.contains(['\'', '\u{2019}', '\u{2BC}']) {
        out.push(name.replace(['\'', '\u{2019}', '\u{2BC}'], ""));
    }
    out
}
/// The parts of a word written as one: "RinaFerreira", "HappyBirthdayRina", "Rina19".
fn joined_parts(word: &str) -> Vec<&str> {
    let mut parts = vec![];
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, c) in word.char_indices() {
        if let Some(p) = prev {
            let case = p.is_lowercase() && c.is_uppercase();
            let digits = p.is_numeric() != c.is_numeric();
            if case || digits {
                parts.push(&word[start..i]);
                start = i;
            }
        }
        prev = Some(c);
    }
    parts.push(&word[start..]);
    parts
}
/// Suffixes that join a name: possessive or plural "s" without an
/// apostrophe, and forms of address ("Rinaben", "Rinaji", "Tarosan").
const NAME_ENDINGS: &[&str] = &["s", "es", "ji", "ben", "bhai", "san", "kun", "chan", "sama"];
/// Arabic words that join the next one: "and", "with", "for", "the".
const ARABIC_PREFIXES: &[&str] = &[
    "وال", "بال", "فال", "كال", "لل", "ال", "و", "ف", "ب", "ل", "ك",
];
/// One label for a word naming several people: unclear which.
fn merge(a: &str, b: &str) -> String {
    if a == b { a.into() } else { UNCLEAR.into() }
}

impl Names {
    pub(crate) fn new(people: &[NamedPerson]) -> Self {
        let mut kept = Vec::new();
        let mut kept_words = BTreeSet::new();
        let mut full = BTreeMap::<Vec<String>, String>::new();
        let mut words: BTreeMap<String, String> = BTreeMap::new();
        let mut unspaced_names = BTreeMap::<String, String>::new();
        for person in people {
            for name in person.names.iter().flat_map(|n| spellings(n)) {
                let parts = words_of(&name);
                if parts.is_empty() {
                    continue;
                }
                match &person.label {
                    None => {
                        kept_words.extend(parts.iter().cloned());
                        kept.push((name, parts));
                    }
                    Some(label) => {
                        let given = parts.iter().flat_map(|p| given_parts(p));
                        for part in parts
                            .iter()
                            .cloned()
                            .chain(given)
                            .filter(|p| !STOP.contains(&p.as_str()))
                        {
                            let target = if unspaced(&part) {
                                &mut unspaced_names
                            } else {
                                &mut words
                            };
                            target
                                .entry(part)
                                .and_modify(|l| *l = merge(l, label))
                                .or_insert_with(|| label.clone());
                        }
                        // Two hidden people with one full name: unclear which.
                        // The full name run together is a word of its own,
                        // as in a handle or a hashtag ("@miaferreira").
                        if parts.len() > 1 {
                            let joined = parts.concat();
                            if !unspaced(&joined) {
                                words
                                    .entry(joined)
                                    .and_modify(|l| *l = merge(l, label))
                                    .or_insert_with(|| label.clone());
                            }
                            full.entry(parts)
                                .and_modify(|l| *l = merge(l, label))
                                .or_insert_with(|| label.clone());
                        }
                    }
                }
            }
        }
        // A word of a kept name that a hidden person shares (a family surname)
        // is kept only inside the kept full name; alone it could be either.
        for (word, label) in words.iter_mut().chain(unspaced_names.iter_mut()) {
            if kept_words.contains(word) {
                *label = merge(label, UNCLEAR);
            }
        }
        let mut full: Vec<_> = full.into_iter().collect();
        full.sort_by(|a, b| (b.0.len(), &a.0).cmp(&(a.0.len(), &b.0)));
        let mut unspaced_names: Vec<_> = unspaced_names.into_iter().collect();
        unspaced_names
            .sort_by(|a, b| (b.0.chars().count(), &a.0).cmp(&(a.0.chars().count(), &b.0)));
        let mut names = Self {
            keep: vec![],
            full,
            words,
            unspaced: unspaced_names,
        };
        // Only a name the rules would change needs shielding: one holding a
        // hidden word, alone or as a hashtag. A name of one word that a
        // hidden person shares ("Ferreira" from "I. R. Ferreira") would shield
        // that word everywhere; it is not kept alone.
        let changed = |name: &str| {
            let tag = format!("#{name}");
            names.filter(name, &[]) != name || names.filter(&tag, &[]) != tag
        };
        let mut keep: Vec<Vec<String>> = kept
            .into_iter()
            .filter(|(name, parts)| {
                let shared = parts.len() == 1
                    && (names.words.contains_key(&parts[0])
                        || names.unspaced.iter().any(|(u, _)| *u == parts[0]));
                !shared && changed(name)
            })
            .map(|(_, parts)| parts)
            .collect();
        keep.sort_by(|a, b| (b.len(), a).cmp(&(a.len(), b)));
        keep.dedup();
        names.keep = keep;
        names
    }

    /// Replaces names. `protect` holds phrases written as they are, such as this
    /// finding's own place ("Trip, Jordan"), even when a hidden person shares a word.
    pub(crate) fn filter(&self, text: &str, protect: &[&str]) -> String {
        let (text, saved) = self.shield(text, &self.protected(protect));
        let mut text = text;
        for (name, label) in &self.unspaced {
            text = replace_unspaced(&text, name, label);
        }
        let tokens = tokenize(&text);
        let mut out = String::new();
        let mut copied = 0;
        let mut i = 0;
        while i < tokens.len() {
            let (start, _, _) = tokens[i];
            if let Some((end_token, label)) = self.full_name_at(&text, &tokens, i) {
                out.push_str(&text[copied..start]);
                out.push_str(label);
                copied = tokens[end_token].1;
                i = end_token + 1;
                continue;
            }
            if let Some(replacement) = self.replace_word(&text, &tokens, i) {
                out.push_str(&text[copied..start]);
                out.push_str(&replacement);
                copied = tokens[i].1;
            }
            i += 1;
        }
        out.push_str(&text[copied..]);
        unshield(&out, &saved)
    }

    /// What word `i` becomes if it names someone: the word itself; the word
    /// with an ending ("Rinas", "Rinaben") or an Arabic prefix ("ونوريد");
    /// a part of a joined word ("RinaFerreira", "Rina19"); or a hashtag or
    /// handle starting with a name of four letters or more, or ending with
    /// one of three or more ("#rinasparty", "#happybirthdaymia", "@mia").
    fn replace_word(
        &self,
        text: &str,
        tokens: &[(usize, usize, String)],
        i: usize,
    ) -> Option<String> {
        let (start, end, word) = &tokens[i];
        if let Some(label) = self.words.get(word) {
            return (!month_date(text, tokens, i)).then(|| label.clone());
        }
        if let Some(label) = self.stem_label(word) {
            return Some(label.to_owned());
        }
        let parts = joined_parts(&text[*start..*end]);
        if parts.len() > 1 {
            let mut out = String::new();
            let mut changed = false;
            let mut after_label = false;
            for part in parts {
                let folded = fold(part);
                let label = (folded.chars().count() >= 3)
                    .then(|| {
                        self.words
                            .get(&folded)
                            .map(String::as_str)
                            .or_else(|| self.stem_label(&folded))
                    })
                    .flatten();
                match label {
                    Some(label) => {
                        if !out.is_empty() {
                            out.push(' ');
                        }
                        out.push_str(label);
                        changed = true;
                        after_label = true;
                    }
                    None => {
                        if after_label {
                            out.push(' ');
                        }
                        out.push_str(part);
                        after_label = false;
                    }
                }
            }
            if changed {
                return Some(out);
            }
        }
        if text[..*start].ends_with(['#', '@']) {
            let found: BTreeSet<&str> = self
                .words
                .iter()
                .filter(|(w, _)| {
                    let n = w.chars().count();
                    !COMMON.contains(&w.as_str())
                        && ((n >= 4 && word.starts_with(w.as_str()))
                            || (n >= 3 && word.ends_with(w.as_str())))
                })
                .map(|(_, l)| l.as_str())
                .collect();
            if let Some(first) = found.first() {
                let label = found
                    .iter()
                    .skip(1)
                    .fold((*first).to_owned(), |a, b| merge(&a, b));
                return Some(label);
            }
        }
        None
    }
    fn stem_label(&self, word: &str) -> Option<&str> {
        let ended = NAME_ENDINGS.iter().find_map(|ending| {
            let stem = word.strip_suffix(ending)?;
            // "Joneses", but not "Lines" for Lin.
            let plural = *ending != "es"
                || ["s", "x", "z", "ch", "sh"]
                    .iter()
                    .any(|e| stem.ends_with(e));
            (plural && stem.chars().count() >= 3 && !COMMON.contains(&stem)).then_some(())?;
            self.words.get(stem).map(String::as_str)
        });
        if ended.is_some() {
            return ended;
        }
        if word
            .chars()
            .next()
            .is_some_and(|c| ('\u{600}'..='\u{6FF}').contains(&c))
        {
            return ARABIC_PREFIXES.iter().find_map(|prefix| {
                let stem = word.strip_prefix(prefix)?;
                (stem.chars().count() >= 2).then_some(())?;
                self.words.get(stem).map(String::as_str)
            });
        }
        None
    }

    /// Photo text: a line naming someone by a word that is also an ordinary
    /// word is dropped; otherwise names are replaced.
    pub(crate) fn filter_photo_line(&self, line: &str) -> Option<String> {
        let (shielded, _) = self.shield(line, &[]);
        let common = tokenize(&shielded)
            .iter()
            .any(|(_, _, word)| self.words.contains_key(word) && COMMON.contains(&word.as_str()));
        (!common).then(|| self.filter(line, &[]))
    }

    fn full_name_at<'a>(
        &'a self,
        text: &str,
        tokens: &[(usize, usize, String)],
        i: usize,
    ) -> Option<(usize, &'a str)> {
        self.full.iter().find_map(|(parts, label)| {
            let end = i + parts.len() - 1;
            let matched = end < tokens.len()
                && parts.iter().enumerate().all(|(k, p)| tokens[i + k].2 == *p)
                && (i..end).all(|k| joined(&text[tokens[k].1..tokens[k + 1].0]));
            matched.then_some((end, label.as_str()))
        })
    }

    /// Protected phrases, such as place names, that need shielding: those the
    /// rules would change alone, or that hold part of a hidden full name. The
    /// rest can't be touched, so skipping them keeps the filter fast when
    /// thousands of place names are protected.
    fn protected(&self, protect: &[&str]) -> Vec<Vec<String>> {
        if self.full.is_empty() && self.words.is_empty() && self.unspaced.is_empty() {
            return Vec::new();
        }
        let unique: BTreeSet<&str> = protect.iter().copied().collect();
        unique
            .into_iter()
            .filter_map(|phrase| {
                let words = words_of(phrase);
                let touched = words
                    .iter()
                    .any(|w| self.full.iter().any(|(full, _)| full.contains(w)))
                    || self.filter(phrase, &[]) != phrase;
                (!words.is_empty() && touched).then_some(words)
            })
            .collect()
    }

    /// Kept names and protected phrases (see `protected`) become
    /// placeholders, so no rule touches them.
    fn shield(&self, text: &str, protect: &[Vec<String>]) -> (String, Vec<String>) {
        let mut phrases: Vec<&Vec<String>> = self.keep.iter().chain(protect).collect();
        phrases.sort_by(|a, b| (b.len(), a).cmp(&(a.len(), b)));
        let mut saved = Vec::new();
        let mut text = text.to_owned();
        for phrase in phrases {
            loop {
                let tokens = tokenize(&text);
                let found = (0..tokens.len()).find(|&i| {
                    let end = i + phrase.len() - 1;
                    end < tokens.len()
                        && phrase
                            .iter()
                            .enumerate()
                            .all(|(k, p)| tokens[i + k].2 == *p)
                        && (i..end).all(|k| joined(&text[tokens[k].1..tokens[k + 1].0]))
                });
                let Some(i) = found else { break };
                let (start, end) = (tokens[i].0, tokens[i + phrase.len() - 1].1);
                saved.push(text[start..end].to_owned());
                text.replace_range(start..end, &format!("\u{E000}{}\u{E001}", saved.len() - 1));
            }
        }
        (text, saved)
    }

    /// Lines where a name word survived outside a kept name or a protected
    /// phrase. Never prints the word. Tests only.
    #[cfg(test)]
    pub(crate) fn problems(&self, text: &str, protect: &[&str]) -> Vec<String> {
        let protect = self.protected(protect);
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let (shielded, _) = self.shield(line, &protect);
            let words = tokenize(&shielded);
            let found = (0..words.len()).any(|i| self.replace_word(&shielded, &words, i).is_some())
                || self
                    .unspaced
                    .iter()
                    .any(|(name, _)| shielded.contains(name.as_str()));
            if found {
                problems.push(format!("line {}: a hidden name", n + 1));
            }
        }
        problems
    }
}

/// "4 May 2021", "May 2019": a month right beside a number on the same line
/// is a date, not a person.
fn month_date(text: &str, tokens: &[(usize, usize, String)], i: usize) -> bool {
    let beside = |a: usize, b: usize| {
        let between = &text[tokens[a].1..tokens[b].0];
        between.chars().count() <= 2 && between.chars().all(|c| matches!(c, ' ' | '\u{a0}' | ','))
    };
    let number = |k: usize| tokens[k].2.chars().all(|c| c.is_ascii_digit());
    super::numbers::MONTH_WORDS.contains(&tokens[i].2.as_str())
        && ((i > 0 && number(i - 1) && beside(i - 1, i))
            || (i + 1 < tokens.len() && number(i + 1) && beside(i, i + 1)))
}

/// A label for a name written without spaces, with a space where it would
/// otherwise touch Latin letters or digits ("P-05 1x", not "P-051x").
fn replace_unspaced(text: &str, name: &str, label: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        let before = rest[..at]
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back());
        out.push_str(&rest[..at]);
        if before.is_some_and(|c| c.is_ascii_alphanumeric()) {
            out.push(' ');
        }
        out.push_str(label);
        rest = &rest[at + name.len()..];
        if rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            out.push(' ');
        }
    }
    out.push_str(rest);
    out
}

fn joined(between: &str) -> bool {
    !between.is_empty()
        && between.chars().count() <= 3
        && between
            .chars()
            .all(|c| matches!(c, ' ' | '\u{a0}' | '\t' | '-' | '.' | '\u{2010}'))
}
/// Words as (byte start, byte end, folded word). Placeholder digits are not words.
fn tokenize(text: &str) -> Vec<(usize, usize, String)> {
    let mut tokens = Vec::new();
    let mut start = None;
    let mut inside_placeholder = false;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match c {
            '\u{E000}' => inside_placeholder = true,
            '\u{E001}' => inside_placeholder = false,
            _ => {}
        }
        if name_char(c) && !inside_placeholder {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            tokens.push((s, i, fold(&text[s..i])));
        }
    }
    tokens
}
fn unshield(text: &str, saved: &[String]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('\u{E000}') {
        out.push_str(&rest[..open]);
        let after = &rest[open + '\u{E000}'.len_utf8()..];
        let close = after.find('\u{E001}').unwrap_or(after.len());
        let index: usize = after[..close].parse().unwrap_or(usize::MAX);
        out.push_str(saved.get(index).map(String::as_str).unwrap_or(""));
        rest = &after[(close + '\u{E001}'.len_utf8()).min(after.len())..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(names: &[&str], label: Option<&str>) -> NamedPerson {
        NamedPerson {
            names: names.iter().map(|s| s.to_string()).collect(),
            label: label.map(str::to_owned),
        }
    }
    /// Sent as written: the owner, adults and a name read from a document.
    /// Hidden: possible children.
    fn names() -> Names {
        Names::new(&[
            person(&["Ilsa Ferreira", "ilsaferreira"], None),
            person(&["Maelis Quorndon"], None),
            person(&["Brindle Oakes"], None),
            person(&["Odile Varga"], None),
            person(&["Rina Ferreira"], Some("P-03")),
            person(&["Sam Okafor"], Some("P-04")),
            person(&["Sam Ruiz"], Some("P-05")),
            person(&["May Chen"], Some("P-06")),
            person(&["José Álvarez", "Pepe"], Some("P-07")),
            person(&["मीरा जोशी"], Some("P-08")),
            person(&["山田太郎"], Some("P-09")),
            person(&["Lin Duarte"], Some("P-10")),
            person(&["Tam Quarch"], Some("P-11")),
            person(&["Ana Silva"], Some("P-12")),
            person(&["Ana Silva"], Some("P-13")),
            person(&["Jordan Lee"], Some("P-14")),
            person(&["Mia Lindqvist"], Some("P-15")),
            person(&["लक्ष्मी राव"], Some("P-16")),
        ])
    }

    #[test]
    fn full_names_first_names_and_any_case_are_replaced() {
        let n = names();
        assert_eq!(
            n.filter("Lunch with Rina Ferreira and RINA's dog", &[]),
            "Lunch with P-03 and P-03's dog"
        );
        assert_eq!(
            n.filter("Jose Alvarez, josé, PEPE", &[]),
            "P-07, P-07, P-07"
        );
    }

    #[test]
    fn a_name_run_together_in_a_handle_or_hashtag_is_replaced() {
        let n = names();
        for (text, out) in [
            ("@mialindqvist", "@P-15"),
            ("mialindqvist2015", "P-15 2015"),
            ("#happybirthdaymia", "#P-15"),
            ("@mia", "@P-15"),
            ("#MiaLindqvist", "#P-15"),
        ] {
            assert_eq!(n.filter(text, &[]), out, "{text}");
            assert_eq!(n.problems(out, &[]), Vec::<String>::new(), "{out}");
        }
        // A short name inside an ordinary word is left alone.
        assert_eq!(n.filter("#miami and mia's", &[]), "#miami and P-15's");
    }

    #[test]
    fn adults_names_pass() {
        let n = names();
        for text in [
            "Ilsa Ferreira met Maelis Quorndon, Brindle Oakes and Odile Varga",
            "Ilsa and ilsaferreira",
        ] {
            assert_eq!(n.filter(text, &[]), text);
            assert!(n.problems(text, &[]).is_empty());
        }
        // Alone, a family name a hidden child shares could be either.
        assert_eq!(n.filter("the Ferreira family", &[]), "the P-00 family");
        // Only a name holding a hidden word is shielded.
        assert_eq!(n.keep, [vec!["ilsa", "ferreira"], vec!["ilsaferreira"]]);
        assert_eq!(n.filter("#ilsaferreira", &[]), "#ilsaferreira");
    }

    #[test]
    fn a_name_shared_by_two_hidden_people_is_unclear() {
        let n = names();
        assert_eq!(
            n.filter("Sam came; Sam Ruiz too", &[]),
            "P-00 came; P-05 too"
        );
        assert_eq!(n.filter("Ana Silva and Ana", &[]), "P-00 and P-00");
    }

    #[test]
    fn other_scripts_are_replaced() {
        let n = names();
        assert_eq!(n.filter("नमस्ते मीरा जोशी", &[]), "नमस्ते P-08");
        assert_eq!(n.filter("मीरा", &[]), "P-08");
        // A virama joins the letters of one word.
        assert_eq!(n.filter("लक्ष्मी का जन्मदिन", &[]), "P-16 का जन्मदिन");
        assert_eq!(n.filter("लक्ष्मी", &[]), "P-16");
        assert_eq!(n.filter("लकड़ी", &[]), "लकड़ी");
        assert_eq!(
            n.filter("お誕生日おめでとう山田太郎さん", &[]),
            "お誕生日おめでとうP-09さん"
        );
    }

    #[test]
    fn a_place_stays_where_it_is_the_place() {
        let n = names();
        assert_eq!(
            n.filter("Trip, Jordan (2019)", &["Jordan"]),
            "Trip, Jordan (2019)"
        );
        assert_eq!(n.filter("Dinner with Jordan", &[]), "Dinner with P-14");
        assert!(n.problems("Trip, Jordan", &["Jordan"]).is_empty());
        assert_eq!(n.problems("Trip, Jordan", &[]).len(), 1);
    }

    #[test]
    fn photo_text_with_a_common_word_name_is_dropped() {
        let n = names();
        assert_eq!(n.filter_photo_line("Closed in May 2019"), None);
        assert_eq!(n.filter_photo_line("May Chen, table 4").as_deref(), None);
        assert_eq!(n.filter("Coffee with May", &[]), "Coffee with P-06");
        // In findings, a month beside a number is a date.
        assert_eq!(
            n.filter("Lisbon · 4 May – 9 May 2021, with May", &[]),
            "Lisbon · 4 May – 9 May 2021, with P-06"
        );
        assert!(n.problems("Lisbon · 4 May – 9 May 2021", &[]).is_empty());
        assert_eq!(n.filter_photo_line("For Rina").as_deref(), Some("For P-03"));
    }

    #[test]
    fn ordinary_words_read_as_names_are_not_replaced_alone() {
        let n = Names::new(&[
            person(&["VALID ONLY"], Some("P-20")),
            person(&["Maria de Souza"], Some("P-21")),
        ]);
        assert_eq!(
            n.filter("Seen on only one day; valid only in 2019", &[]),
            "Seen on only one day; P-20 in 2019"
        );
        assert_eq!(
            n.filter("de Souza, Maria de Souza, Maria", &[]),
            "de P-21, P-21, P-21"
        );
        assert!(n.problems("Seen with you on only one day", &[]).is_empty());
    }

    #[test]
    fn words_inside_other_words_are_left_alone() {
        let n = names();
        for text in [
            "Samsung phone, Leeds, Jordanian food",
            // "es" makes a plural only after s, x, z, ch or sh: not Lin's.
            "Lines and lanes",
            // A hashtag names someone at its start or end only.
            "#carinavalley",
        ] {
            assert_eq!(n.filter(text, &[]), text);
        }
        assert_eq!(
            n.filter("Dinner at the Quarches", &[]),
            "Dinner at the P-11"
        );
        assert_eq!(n.filter("#rinasparty", &[]), "#P-03");
        assert_eq!(n.filter("#happybirthdayrina", &[]), "#P-03");
    }

    #[test]
    fn the_final_check_finds_a_childs_name_that_survived() {
        let n = names();
        assert_eq!(
            n.problems("ok\nwith Rina\nIlsa Ferreira and Brindle Oakes", &[]),
            vec!["line 2: a hidden name"]
        );
        assert!(
            n.problems(&n.filter("with Rina and Sam", &[]), &[])
                .is_empty()
        );
    }
}
