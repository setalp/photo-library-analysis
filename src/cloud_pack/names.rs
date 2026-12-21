//! Folding names and words so the same name matches however it is written.
//! Names are never hidden: every name the owner gave, a possible child's
//! included, is sent as written.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_ignores_case_and_accents() {
        assert_eq!(fold("JOSÉ"), "jose");
        assert_eq!(fold("Strauß"), "strauss");
        assert!(name_char('\u{094D}'));
    }
}
