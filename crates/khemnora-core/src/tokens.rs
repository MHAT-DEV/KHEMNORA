//! Token accounting.
//!
//! No bundled model tokenizer exists, so KHEMNORA defaults to a transparent
//! heuristic estimate. [`Tokenizer`] is the adapter seam for exact tokenizers
//! (provider-specific vocabularies) when one is available.

use std::fmt::Debug;

use serde::{Deserialize, Serialize};

/// Counts tokens for a piece of text.
pub trait Tokenizer: Debug + Send + Sync {
    /// Stable tokenizer name recorded with estimates.
    fn name(&self) -> &str;

    /// Estimated or exact token count for `text`.
    fn count(&self, text: &str) -> usize;

    /// Whether [`Tokenizer::count`] is exact or an estimate.
    fn is_exact(&self) -> bool {
        false
    }

    /// Truncate `text` to at most `max_tokens`, on a character boundary.
    ///
    /// The default implementation binary-searches character prefixes using
    /// [`Tokenizer::count`], so it works with any tokenizer.
    fn truncate(&self, text: &str, max_tokens: usize) -> String {
        if max_tokens == 0 {
            return String::new();
        }
        if self.count(text) <= max_tokens {
            return text.to_string();
        }
        let mut low = 0usize;
        let mut high = text.chars().count();
        while low < high {
            let mid = (low + high).div_ceil(2);
            let candidate: String = text.chars().take(mid).collect();
            if self.count(&candidate) <= max_tokens {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        text.chars().take(low).collect()
    }
}

/// Transparent heuristic tokenizer.
///
/// Estimates from character classes: Latin text averages roughly four
/// characters per token, while scripts without word spaces (Thai, CJK) average
/// fewer. Marked as an estimate, never as exact.
#[derive(Debug, Clone, Copy, Default)]
pub struct HeuristicTokenizer;

/// Fixed-point scale of the heuristic accumulator: 8 units = 1 token.
///
/// Integer units keep the running total exact and non-decreasing, so a prefix
/// never costs more than the full text it starts.
const UNITS_PER_TOKEN: usize = 8;

/// Cost of one ASCII alphanumeric character: 2/8 token, i.e. ~4 chars per token.
const ASCII_WORD_CHAR: usize = 2;
/// Extra cost for the first character of an ASCII word, so short words still
/// cost something (a lone "a" is one token, not zero).
const ASCII_WORD_START: usize = 2;
/// Cost of ASCII punctuation, operators and other symbols.
const ASCII_SYMBOL: usize = 2;
/// Cost of one character in scripts written without spaces (Thai, CJK,
/// Hangul): 4/8 token, i.e. ~2 chars per token.
const DENSE_SCRIPT_CHAR: usize = 4;
/// Cost of any other non-ASCII character (emoji, combining marks, other
/// scripts): same conservative density as dense scripts.
const OTHER_CHAR: usize = 4;

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// Scripts that pack more meaning per character and are written without word
/// spaces; they need more tokens per character than Latin text.
fn is_dense_script(c: char) -> bool {
    matches!(
        c as u32,
        0x0E00..=0x0E7F // Thai
            | 0x3000..=0x30FF // CJK punctuation, Hiragana, Katakana
            | 0x3400..=0x4DBF // CJK extension A
            | 0x4E00..=0x9FFF // CJK unified ideographs
            | 0xAC00..=0xD7AF // Hangul syllables
            | 0xF900..=0xFAFF // CJK compatibility ideographs
            | 0xFF00..=0xFFEF // Fullwidth forms
    )
}

impl Tokenizer for HeuristicTokenizer {
    fn name(&self) -> &str {
        "heuristic-v1"
    }

    /// Single-pass estimate over character classes, in eighths of a token.
    ///
    /// | class                                          | units |
    /// |------------------------------------------------|-------|
    /// | whitespace                                     | 0     |
    /// | first character of an ASCII word                | +2    |
    /// | ASCII alphanumeric                             | 2     |
    /// | other ASCII (punctuation, operators, symbols)   | 2     |
    /// | Thai, CJK, Hangul, fullwidth forms              | 4     |
    /// | other non-ASCII (emoji, combining marks, ...)   | 4     |
    ///
    /// The total is floored to whole tokens, with a minimum of one token for
    /// any non-empty, non-whitespace text. Calibration targets: English prose
    /// averages ~4 characters per token, Thai and CJK ~2 characters per token.
    fn count(&self, text: &str) -> usize {
        let mut units = 0usize;
        let mut in_ascii_word = false;
        for c in text.chars() {
            if c.is_whitespace() {
                in_ascii_word = false;
            } else if is_word_char(c) {
                if !in_ascii_word {
                    units += ASCII_WORD_START;
                    in_ascii_word = true;
                }
                units += ASCII_WORD_CHAR;
            } else {
                in_ascii_word = false;
                units += if is_dense_script(c) {
                    DENSE_SCRIPT_CHAR
                } else if c.is_ascii() {
                    ASCII_SYMBOL
                } else {
                    OTHER_CHAR
                };
            }
        }
        if units == 0 {
            0
        } else {
            (units / UNITS_PER_TOKEN).max(1)
        }
    }
}

/// A counted token value plus its provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenEstimate {
    pub tokens: usize,
    /// False when the value comes from a heuristic.
    pub exact: bool,
    pub tokenizer: String,
}

/// Count `text` with `tokenizer`, recording provenance.
pub fn estimate(text: &str, tokenizer: &dyn Tokenizer) -> TokenEstimate {
    TokenEstimate {
        tokens: tokenizer.count(text),
        exact: tokenizer.is_exact(),
        tokenizer: tokenizer.name().to_string(),
    }
}
