//! Language-aware text preparation for the derived FTS index.
//!
//! SQLite's `unicode61` tokenizer is word based, so an unsegmented script such
//! as Thai, Chinese or Japanese becomes one very long token. Both the indexed
//! text and the query are therefore expanded into overlapping character bigrams
//! for runs of unsegmented script. Bigrams keep substring matching useful
//! without a dictionary, and the same function is used on both sides so index
//! and query always agree.
//!
//! The authoritative memory text is never changed: this only shapes derived
//! FTS data.
//!
//! Both sides of the index use the same Unicode compatibility normalization
//! (NFKC), so a full-width or decomposed form of a character matches its
//! canonical form. Existing derived FTS rows written before this rule need one
//! `khem index --rebuild`; authoritative memories are untouched.

use unicode_normalization::UnicodeNormalization;

/// One searchable unit produced from user text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SearchUnit {
    /// A complete token.
    Token(String),
    /// A short token that may be a prefix of an indexed token (single
    /// unsegmented character), so it stays useful against bigram-indexed text.
    Prefix(String),
    /// An ordered token sequence, matched as an FTS5 phrase.
    Phrase(Vec<String>),
    /// Several phrase windows from one long run. The FTS builder requires a
    /// match in both halves so one common window cannot carry an unrelated hit.
    Balanced(Vec<Vec<String>>),
}

/// Bigrams in one query phrase window. Three bigrams cover four characters,
/// which is long enough to be selective and short enough to survive a word or
/// compound boundary inside a longer run.
const QUERY_WINDOW: usize = 4;
/// Windows emitted per unsegmented run; the FTS token cap bounds the rest.
const MAX_QUERY_WINDOWS: usize = 4;

/// Scripts written without spaces between words: Thai, Han, Hiragana, Katakana
/// and Hangul. They are indexed as overlapping bigrams.
fn is_unsegmented(c: char) -> bool {
    matches!(
        c as u32,
        0x0E00..=0x0E7F   // Thai
        | 0x1100..=0x11FF // Hangul Jamo
        | 0x3040..=0x30FF // Hiragana, Katakana
        | 0x3130..=0x318F // Hangul compatibility Jamo
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK unified ideographs
        | 0xAC00..=0xD7AF // Hangul syllables
        | 0xF900..=0xFAFF // CJK compatibility ideographs
        | 0x20000..=0x2FA1F // CJK extensions B-F
    )
}

/// Split text into tokens and phrases using one consistent rule set.
pub(crate) fn search_units(text: &str) -> Vec<SearchUnit> {
    let mut units = Vec::new();
    let mut run: Vec<char> = Vec::new();
    let mut word = String::new();

    fn flush_run(run: &mut Vec<char>, units: &mut Vec<SearchUnit>) {
        match run.len() {
            0 => {}
            1 => units.push(SearchUnit::Prefix(run[0].to_string())),
            _ => {
                let bigrams: Vec<String> =
                    run.windows(2).map(|pair| pair.iter().collect()).collect();
                if bigrams.len() <= QUERY_WINDOW {
                    units.push(SearchUnit::Phrase(bigrams));
                } else {
                    // Overlapping phrase windows instead of one phrase over the
                    // whole run: a compound or word boundary inside the query
                    // then breaks only the windows that cross it.
                    let windows = bigrams.len() - QUERY_WINDOW + 1;
                    let step = if windows > MAX_QUERY_WINDOWS {
                        (windows as f64 / MAX_QUERY_WINDOWS as f64).ceil() as usize
                    } else {
                        1
                    };
                    let selected: Vec<Vec<String>> = (0..windows)
                        .step_by(step)
                        .take(MAX_QUERY_WINDOWS)
                        .map(|start| bigrams[start..start + QUERY_WINDOW].to_vec())
                        .collect();
                    if selected.len() >= 4 {
                        units.push(SearchUnit::Balanced(selected));
                    } else {
                        units.extend(selected.into_iter().map(SearchUnit::Phrase));
                    }
                }
            }
        }
        run.clear();
    }

    fn flush_word(word: &mut String, units: &mut Vec<SearchUnit>) {
        if !word.is_empty() {
            units.push(SearchUnit::Token(std::mem::take(word)));
        }
    }

    for c in text.nfkc() {
        if is_unsegmented(c) {
            flush_word(&mut word, &mut units);
            run.push(c);
        } else if c.is_alphanumeric() || c == '_' {
            flush_run(&mut run, &mut units);
            word.extend(c.to_lowercase());
        } else {
            flush_run(&mut run, &mut units);
            flush_word(&mut word, &mut units);
        }
    }
    flush_run(&mut run, &mut units);
    flush_word(&mut word, &mut units);
    units
}

/// Text stored in the FTS table for one field.
///
/// The index always gets every bigram of an unsegmented run. Query windows are
/// only a query-side construct; using them here would hide bigrams from the
/// index.
pub(crate) fn segment_for_fts(text: &str) -> String {
    let mut tokens = Vec::new();
    let mut run: Vec<char> = Vec::new();
    let mut word = String::new();

    fn flush_run(run: &mut Vec<char>, tokens: &mut Vec<String>) {
        match run.len() {
            0 => {}
            1 => tokens.push(run[0].to_string()),
            _ => tokens.extend(run.windows(2).map(|pair| pair.iter().collect::<String>())),
        }
        run.clear();
    }

    fn flush_word(word: &mut String, tokens: &mut Vec<String>) {
        if !word.is_empty() {
            tokens.push(std::mem::take(word));
        }
    }

    for c in text.nfkc() {
        if is_unsegmented(c) {
            flush_word(&mut word, &mut tokens);
            run.push(c);
        } else if c.is_alphanumeric() || c == '_' {
            flush_run(&mut run, &mut tokens);
            word.extend(c.to_lowercase());
        } else {
            flush_run(&mut run, &mut tokens);
            flush_word(&mut word, &mut tokens);
        }
    }
    flush_run(&mut run, &mut tokens);
    flush_word(&mut word, &mut tokens);
    tokens.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_unchanged() {
        assert_eq!(
            segment_for_fts("SQLite FTS5, WAL mode"),
            "sqlite fts5 wal mode"
        );
        assert_eq!(
            search_units("Rust ownership"),
            vec![
                SearchUnit::Token("rust".into()),
                SearchUnit::Token("ownership".into())
            ]
        );
    }

    #[test]
    fn thai_runs_become_overlapping_bigrams() {
        assert_eq!(segment_for_fts("กรุงเทพ"), "กร รุ ุง งเ เท ทพ");
        assert_eq!(segment_for_fts("ก"), "ก");
        assert_eq!(search_units("ก"), vec![SearchUnit::Prefix("ก".into())]);
    }

    #[test]
    fn chinese_and_japanese_runs_become_bigrams() {
        assert_eq!(segment_for_fts("中文"), "中文");
        assert_eq!(segment_for_fts("我喜欢"), "我喜 喜欢");
        // A mixed Han/Kana run is still one contiguous bigram sequence.
        assert_eq!(segment_for_fts("日本語"), "日本 本語");
    }

    #[test]
    fn mixed_scripts_keep_both_sides() {
        let segmented = segment_for_fts("ใช้ SQLite เก็บความจำ");
        assert!(segmented.starts_with("ใช ช้ sqlite "), "{segmented}");
        // NFKC decomposes SARA AM into NIKHAHIT + SARA AA; both sides of the
        // index use the same form, so the Thai content remains searchable.
        assert!(
            segmented.contains("จ\u{0E4D} \u{0E4D}\u{0E32}"),
            "{segmented}"
        );
        assert!(!segmented.contains("SQLite"), "{segmented}");

        let mixed = segment_for_fts("KHEMNORA 知识 库");
        assert!(mixed.contains("khemnora"), "{mixed}");
        assert!(mixed.contains("知识"), "{mixed}");
    }

    #[test]
    fn compatibility_forms_match_their_canonical_form() {
        // Full-width Latin letters fold to ASCII.
        assert_eq!(segment_for_fts("ＫＨＥＭＮＯＲＡ"), "khemnora");
        // Half-width Katakana folds to full-width; both index identically.
        assert_eq!(segment_for_fts("ｶﾀｶﾅ"), segment_for_fts("カタカナ"));
        // A decomposed Latin accent composes before tokenization.
        assert_eq!(segment_for_fts("e\u{301}"), segment_for_fts("é"));
        // Hangul Jamo compose into syllables.
        assert_eq!(
            segment_for_fts("\u{1112}\u{1161}\u{11AB}"),
            segment_for_fts("한")
        );
    }

    #[test]
    fn query_and_index_apply_the_same_normalization() {
        assert_eq!(
            search_units("Ｃａｆｅ\u{301} 日本語"),
            search_units("Café 日本語")
        );
    }
}
