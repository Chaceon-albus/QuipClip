//! The punctuation of Unicode: the characters of the general category P (Pc, Pd, Ps, Pe, Pi, Pf
//! and Po). The standard library has no such test for a character outside ASCII.
//!
//! [`PUNCTUATION`] was generated from the Unicode Character Database 17.0.0, as Python 3.15.3
//! gives it (`unicodedata.category`), as the maximal runs of code points whose category starts
//! with `P`. A character that a later version of Unicode adds to the category is not in it.

/// The inclusive ranges of the code points of the general category P, in ascending order. No two
/// ranges touch.
pub const PUNCTUATION: &[(char, char)] = &[
    ('\u{0021}', '\u{0023}'),
    ('\u{0025}', '\u{002A}'),
    ('\u{002C}', '\u{002F}'),
    ('\u{003A}', '\u{003B}'),
    ('\u{003F}', '\u{0040}'),
    ('\u{005B}', '\u{005D}'),
    ('\u{005F}', '\u{005F}'),
    ('\u{007B}', '\u{007B}'),
    ('\u{007D}', '\u{007D}'),
    ('\u{00A1}', '\u{00A1}'),
    ('\u{00A7}', '\u{00A7}'),
    ('\u{00AB}', '\u{00AB}'),
    ('\u{00B6}', '\u{00B7}'),
    ('\u{00BB}', '\u{00BB}'),
    ('\u{00BF}', '\u{00BF}'),
    ('\u{037E}', '\u{037E}'),
    ('\u{0387}', '\u{0387}'),
    ('\u{055A}', '\u{055F}'),
    ('\u{0589}', '\u{058A}'),
    ('\u{05BE}', '\u{05BE}'),
    ('\u{05C0}', '\u{05C0}'),
    ('\u{05C3}', '\u{05C3}'),
    ('\u{05C6}', '\u{05C6}'),
    ('\u{05F3}', '\u{05F4}'),
    ('\u{0609}', '\u{060A}'),
    ('\u{060C}', '\u{060D}'),
    ('\u{061B}', '\u{061B}'),
    ('\u{061D}', '\u{061F}'),
    ('\u{066A}', '\u{066D}'),
    ('\u{06D4}', '\u{06D4}'),
    ('\u{0700}', '\u{070D}'),
    ('\u{07F7}', '\u{07F9}'),
    ('\u{0830}', '\u{083E}'),
    ('\u{085E}', '\u{085E}'),
    ('\u{0964}', '\u{0965}'),
    ('\u{0970}', '\u{0970}'),
    ('\u{09FD}', '\u{09FD}'),
    ('\u{0A76}', '\u{0A76}'),
    ('\u{0AF0}', '\u{0AF0}'),
    ('\u{0C77}', '\u{0C77}'),
    ('\u{0C84}', '\u{0C84}'),
    ('\u{0DF4}', '\u{0DF4}'),
    ('\u{0E4F}', '\u{0E4F}'),
    ('\u{0E5A}', '\u{0E5B}'),
    ('\u{0F04}', '\u{0F12}'),
    ('\u{0F14}', '\u{0F14}'),
    ('\u{0F3A}', '\u{0F3D}'),
    ('\u{0F85}', '\u{0F85}'),
    ('\u{0FD0}', '\u{0FD4}'),
    ('\u{0FD9}', '\u{0FDA}'),
    ('\u{104A}', '\u{104F}'),
    ('\u{10FB}', '\u{10FB}'),
    ('\u{1360}', '\u{1368}'),
    ('\u{1400}', '\u{1400}'),
    ('\u{166E}', '\u{166E}'),
    ('\u{169B}', '\u{169C}'),
    ('\u{16EB}', '\u{16ED}'),
    ('\u{1735}', '\u{1736}'),
    ('\u{17D4}', '\u{17D6}'),
    ('\u{17D8}', '\u{17DA}'),
    ('\u{1800}', '\u{180A}'),
    ('\u{1944}', '\u{1945}'),
    ('\u{1A1E}', '\u{1A1F}'),
    ('\u{1AA0}', '\u{1AA6}'),
    ('\u{1AA8}', '\u{1AAD}'),
    ('\u{1B4E}', '\u{1B4F}'),
    ('\u{1B5A}', '\u{1B60}'),
    ('\u{1B7D}', '\u{1B7F}'),
    ('\u{1BFC}', '\u{1BFF}'),
    ('\u{1C3B}', '\u{1C3F}'),
    ('\u{1C7E}', '\u{1C7F}'),
    ('\u{1CC0}', '\u{1CC7}'),
    ('\u{1CD3}', '\u{1CD3}'),
    ('\u{2010}', '\u{2027}'),
    ('\u{2030}', '\u{2043}'),
    ('\u{2045}', '\u{2051}'),
    ('\u{2053}', '\u{205E}'),
    ('\u{207D}', '\u{207E}'),
    ('\u{208D}', '\u{208E}'),
    ('\u{2308}', '\u{230B}'),
    ('\u{2329}', '\u{232A}'),
    ('\u{2768}', '\u{2775}'),
    ('\u{27C5}', '\u{27C6}'),
    ('\u{27E6}', '\u{27EF}'),
    ('\u{2983}', '\u{2998}'),
    ('\u{29D8}', '\u{29DB}'),
    ('\u{29FC}', '\u{29FD}'),
    ('\u{2CF9}', '\u{2CFC}'),
    ('\u{2CFE}', '\u{2CFF}'),
    ('\u{2D70}', '\u{2D70}'),
    ('\u{2E00}', '\u{2E2E}'),
    ('\u{2E30}', '\u{2E4F}'),
    ('\u{2E52}', '\u{2E5D}'),
    ('\u{3001}', '\u{3003}'),
    ('\u{3008}', '\u{3011}'),
    ('\u{3014}', '\u{301F}'),
    ('\u{3030}', '\u{3030}'),
    ('\u{303D}', '\u{303D}'),
    ('\u{30A0}', '\u{30A0}'),
    ('\u{30FB}', '\u{30FB}'),
    ('\u{A4FE}', '\u{A4FF}'),
    ('\u{A60D}', '\u{A60F}'),
    ('\u{A673}', '\u{A673}'),
    ('\u{A67E}', '\u{A67E}'),
    ('\u{A6F2}', '\u{A6F7}'),
    ('\u{A874}', '\u{A877}'),
    ('\u{A8CE}', '\u{A8CF}'),
    ('\u{A8F8}', '\u{A8FA}'),
    ('\u{A8FC}', '\u{A8FC}'),
    ('\u{A92E}', '\u{A92F}'),
    ('\u{A95F}', '\u{A95F}'),
    ('\u{A9C1}', '\u{A9CD}'),
    ('\u{A9DE}', '\u{A9DF}'),
    ('\u{AA5C}', '\u{AA5F}'),
    ('\u{AADE}', '\u{AADF}'),
    ('\u{AAF0}', '\u{AAF1}'),
    ('\u{ABEB}', '\u{ABEB}'),
    ('\u{FD3E}', '\u{FD3F}'),
    ('\u{FE10}', '\u{FE19}'),
    ('\u{FE30}', '\u{FE52}'),
    ('\u{FE54}', '\u{FE61}'),
    ('\u{FE63}', '\u{FE63}'),
    ('\u{FE68}', '\u{FE68}'),
    ('\u{FE6A}', '\u{FE6B}'),
    ('\u{FF01}', '\u{FF03}'),
    ('\u{FF05}', '\u{FF0A}'),
    ('\u{FF0C}', '\u{FF0F}'),
    ('\u{FF1A}', '\u{FF1B}'),
    ('\u{FF1F}', '\u{FF20}'),
    ('\u{FF3B}', '\u{FF3D}'),
    ('\u{FF3F}', '\u{FF3F}'),
    ('\u{FF5B}', '\u{FF5B}'),
    ('\u{FF5D}', '\u{FF5D}'),
    ('\u{FF5F}', '\u{FF65}'),
    ('\u{10100}', '\u{10102}'),
    ('\u{1039F}', '\u{1039F}'),
    ('\u{103D0}', '\u{103D0}'),
    ('\u{1056F}', '\u{1056F}'),
    ('\u{10857}', '\u{10857}'),
    ('\u{1091F}', '\u{1091F}'),
    ('\u{1093F}', '\u{1093F}'),
    ('\u{10A50}', '\u{10A58}'),
    ('\u{10A7F}', '\u{10A7F}'),
    ('\u{10AF0}', '\u{10AF6}'),
    ('\u{10B39}', '\u{10B3F}'),
    ('\u{10B99}', '\u{10B9C}'),
    ('\u{10D6E}', '\u{10D6E}'),
    ('\u{10EAD}', '\u{10EAD}'),
    ('\u{10ED0}', '\u{10ED0}'),
    ('\u{10F55}', '\u{10F59}'),
    ('\u{10F86}', '\u{10F89}'),
    ('\u{11047}', '\u{1104D}'),
    ('\u{110BB}', '\u{110BC}'),
    ('\u{110BE}', '\u{110C1}'),
    ('\u{11140}', '\u{11143}'),
    ('\u{11174}', '\u{11175}'),
    ('\u{111C5}', '\u{111C8}'),
    ('\u{111CD}', '\u{111CD}'),
    ('\u{111DB}', '\u{111DB}'),
    ('\u{111DD}', '\u{111DF}'),
    ('\u{11238}', '\u{1123D}'),
    ('\u{112A9}', '\u{112A9}'),
    ('\u{113D4}', '\u{113D5}'),
    ('\u{113D7}', '\u{113D8}'),
    ('\u{1144B}', '\u{1144F}'),
    ('\u{1145A}', '\u{1145B}'),
    ('\u{1145D}', '\u{1145D}'),
    ('\u{114C6}', '\u{114C6}'),
    ('\u{115C1}', '\u{115D7}'),
    ('\u{11641}', '\u{11643}'),
    ('\u{11660}', '\u{1166C}'),
    ('\u{116B9}', '\u{116B9}'),
    ('\u{1173C}', '\u{1173E}'),
    ('\u{1183B}', '\u{1183B}'),
    ('\u{11944}', '\u{11946}'),
    ('\u{119E2}', '\u{119E2}'),
    ('\u{11A3F}', '\u{11A46}'),
    ('\u{11A9A}', '\u{11A9C}'),
    ('\u{11A9E}', '\u{11AA2}'),
    ('\u{11B00}', '\u{11B09}'),
    ('\u{11BE1}', '\u{11BE1}'),
    ('\u{11C41}', '\u{11C45}'),
    ('\u{11C70}', '\u{11C71}'),
    ('\u{11EF7}', '\u{11EF8}'),
    ('\u{11F43}', '\u{11F4F}'),
    ('\u{11FFF}', '\u{11FFF}'),
    ('\u{12470}', '\u{12474}'),
    ('\u{12FF1}', '\u{12FF2}'),
    ('\u{16A6E}', '\u{16A6F}'),
    ('\u{16AF5}', '\u{16AF5}'),
    ('\u{16B37}', '\u{16B3B}'),
    ('\u{16B44}', '\u{16B44}'),
    ('\u{16D6D}', '\u{16D6F}'),
    ('\u{16E97}', '\u{16E9A}'),
    ('\u{16FE2}', '\u{16FE2}'),
    ('\u{1BC9F}', '\u{1BC9F}'),
    ('\u{1DA87}', '\u{1DA8B}'),
    ('\u{1E5FF}', '\u{1E5FF}'),
    ('\u{1E95E}', '\u{1E95F}'),
];

/// True for a character of the general category P ([`PUNCTUATION`]).
#[must_use]
pub fn is_punctuation(ch: char) -> bool {
    // The ranges are sorted and do not overlap, so the last range that starts at or before `ch`
    // is the only one that can hold it.
    let after = PUNCTUATION.partition_point(|(first, _)| *first <= ch);
    after > 0 && ch <= PUNCTUATION[after - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ranges_are_in_order_and_apart() {
        for (first, last) in PUNCTUATION {
            assert!(first <= last, "{first:?} {last:?}");
        }
        for pair in PUNCTUATION.windows(2) {
            // A gap of one code point at least, so no two ranges touch.
            assert!(u32::from(pair[0].1) + 1 < u32::from(pair[1].0), "{pair:?}");
        }
        assert_eq!(PUNCTUATION.len(), 199);
        let count: u32 = PUNCTUATION
            .iter()
            .map(|(first, last)| u32::from(*last) - u32::from(*first) + 1)
            .sum();
        assert_eq!(count, 856);
    }

    #[test]
    fn ascii_punctuation_is_the_ascii_marks_less_the_symbols() {
        // `is_ascii_punctuation` also takes the nine ASCII symbols of the categories Sc, Sm and
        // Sk.
        for byte in 0_u8..=127 {
            let ch = char::from(byte);
            let expected = ch.is_ascii_punctuation() && !"$+<=>^`|~".contains(ch);
            assert_eq!(is_punctuation(ch), expected, "{ch:?}");
        }
    }

    #[test]
    fn no_end_of_a_range_is_a_letter_a_digit_a_space_or_a_control() {
        for (first, last) in PUNCTUATION {
            for ch in [*first, *last] {
                assert!(is_punctuation(ch), "{ch:?}");
                assert!(!ch.is_alphanumeric(), "{ch:?}");
                assert!(!ch.is_whitespace(), "{ch:?}");
                assert!(!ch.is_control(), "{ch:?}");
            }
        }
    }

    #[test]
    fn the_marks_of_the_three_languages_are_punctuation_and_the_symbols_are_not() {
        for ch in [
            '。', '，', '、', '；', '：', '！', '？', '「', '」', '『', '』', '【', '】', '《',
            '》', '（', '）', '…', '—', '–', '‐', '“', '”', '‘', '’', '・', '〜', '％', '＠', '¡',
            '¿', '§', '¶', '«', '»', '_', '‿', '؟', '।',
        ] {
            assert!(is_punctuation(ch), "{ch:?}");
        }
        for ch in [
            '+', '$', '^', '`', '|', '~', '<', '=', '>', '♪', '￥', '＄', '＋', '～', '〒', '©',
            '°', '€', '々', '〆', 'a', '1', '中', 'あ', ' ', '\u{3000}', '\u{1}',
        ] {
            assert!(!is_punctuation(ch), "{ch:?}");
        }
    }

    #[test]
    fn the_first_and_the_last_range_hold_their_ends_only() {
        assert!(!is_punctuation('\u{20}'));
        assert!(is_punctuation('\u{21}'));
        assert!(is_punctuation('\u{23}'));
        assert!(!is_punctuation('\u{24}'));
        assert!(!is_punctuation('\u{1E95D}'));
        assert!(is_punctuation('\u{1E95E}'));
        assert!(is_punctuation('\u{1E95F}'));
        assert!(!is_punctuation('\u{1E960}'));
        assert!(!is_punctuation(char::MAX));
    }
}
