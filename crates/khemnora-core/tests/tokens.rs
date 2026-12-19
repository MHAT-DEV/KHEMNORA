use khemnora_core::tokens::{estimate, HeuristicTokenizer, Tokenizer};

const ENGLISH: &str = "The quick brown fox jumps over the lazy dog near the river bank.";

const THAI: &str = "สวัสดีครับ ผมชื่อสมชาย ฉันทำงานที่กรุงเทพมหานคร";

const THAI_NO_SPACES: &str = "สวัสดีครับผมชื่อสมชายฉันทำงานที่กรุงเทพมหานคร";

const MIXED: &str = "KHEMNORA เก็บ knowledge ไว้ใน SQLite ฐานข้อมูล local-first";

const CODE: &str = "fn main() { let values: Vec<u8> = vec![1, 2, 3]; println!(\"{values:?}\"); }";

const EMOJI: &str = "😀🚀👩‍💻🇹🇭";

fn assert_monotonic(tokenizer: &HeuristicTokenizer, text: &str) {
    let mut previous = 0;
    for (index, _) in text.char_indices() {
        let count = tokenizer.count(&text[..index]);
        assert!(
            count >= previous,
            "prefix of {text:?} at byte {index} dropped from {previous} to {count}"
        );
        previous = count;
    }
    let total = tokenizer.count(text);
    assert!(
        total >= previous,
        "full text {text:?} counted {total}, below last prefix {previous}"
    );
}

#[test]
fn empty_and_whitespace_count_zero() {
    let tokenizer = HeuristicTokenizer;
    assert_eq!(tokenizer.count(""), 0);
    assert_eq!(tokenizer.count(" \t\r\n"), 0);
    assert_eq!(tokenizer.count("\u{00A0}\u{3000}"), 0);
}

#[test]
fn english_scales_with_words() {
    let tokenizer = HeuristicTokenizer;
    let short = tokenizer.count(ENGLISH);
    assert!(short > 0);
    let repeated = format!("{ENGLISH} {ENGLISH} {ENGLISH} {ENGLISH}");
    let long = tokenizer.count(&repeated);
    assert!(
        long >= short * 3,
        "expected roughly linear growth with words: {short} -> {long}"
    );
    let chars_per_token = ENGLISH.chars().count() as f64 / short as f64;
    assert!(
        (2.0..=8.0).contains(&chars_per_token),
        "Latin prose should average near 4 chars/token, got {chars_per_token}"
    );
}

#[test]
fn thai_costs_at_least_as_much_as_ascii() {
    let tokenizer = HeuristicTokenizer;
    let thai = tokenizer.count(THAI_NO_SPACES);
    let ascii_letters: String = "a".repeat(THAI_NO_SPACES.chars().count());
    assert!(
        thai >= tokenizer.count(&ascii_letters),
        "Thai {thai} should not be cheaper than plain letters"
    );

    // Same character length as English prose: Thai is denser per character.
    let ascii_prose: String = ENGLISH.chars().cycle().take(THAI.chars().count()).collect();
    assert!(
        tokenizer.count(THAI) >= tokenizer.count(&ascii_prose),
        "Thai {} should be at least ASCII prose {}",
        tokenizer.count(THAI),
        tokenizer.count(&ascii_prose)
    );
}

#[test]
fn mixed_thai_english_is_handled() {
    let tokenizer = HeuristicTokenizer;
    let mixed = tokenizer.count(MIXED);
    assert!(mixed > 0);
    assert!(mixed >= tokenizer.count("KHEMNORA"));
    assert!(mixed >= tokenizer.count("กรุงเทพ"));
    assert!(mixed > tokenizer.count("KHEMNORA") + tokenizer.count("กรุงเทพ"));
}

#[test]
fn code_and_emoji_are_counted_without_panic() {
    let tokenizer = HeuristicTokenizer;
    assert!(tokenizer.count(CODE) > 0);
    assert!(tokenizer.count(EMOJI) > 0);
    assert_monotonic(&tokenizer, CODE);
    assert_monotonic(&tokenizer, EMOJI);
}

#[test]
fn count_is_monotonic_over_prefixes() {
    let tokenizer = HeuristicTokenizer;
    for text in [ENGLISH, THAI, THAI_NO_SPACES, MIXED, CODE, EMOJI] {
        assert_monotonic(&tokenizer, text);
    }
}

#[test]
fn estimate_reports_heuristic_provenance() {
    let tokenizer = HeuristicTokenizer;
    let estimate = estimate(ENGLISH, &tokenizer);
    assert_eq!(estimate.tokens, tokenizer.count(ENGLISH));
    assert_eq!(estimate.tokenizer, "heuristic-v1");
    assert!(!estimate.exact);
}

#[derive(Debug)]
struct CharTokenizer;

impl Tokenizer for CharTokenizer {
    fn name(&self) -> &str {
        "char-exact"
    }

    fn count(&self, text: &str) -> usize {
        text.chars().count()
    }

    fn is_exact(&self) -> bool {
        true
    }
}

#[test]
fn estimate_reports_exact_tokenizer() {
    let estimate = estimate("ทดสอบ", &CharTokenizer);
    assert_eq!(estimate.tokens, 5);
    assert!(estimate.exact);
    assert_eq!(estimate.tokenizer, "char-exact");
}

#[test]
fn truncate_zero_is_empty() {
    let tokenizer = HeuristicTokenizer;
    assert_eq!(tokenizer.truncate(ENGLISH, 0), "");
    assert_eq!(tokenizer.truncate("", 0), "");
}

#[test]
fn truncate_huge_returns_original() {
    let tokenizer = HeuristicTokenizer;
    assert_eq!(tokenizer.truncate(THAI, usize::MAX), THAI);
    assert_eq!(tokenizer.truncate("", usize::MAX), "");
}

#[test]
fn truncate_respects_budget_and_char_boundaries() {
    let tokenizer = HeuristicTokenizer;
    let total_chars = THAI.chars().count();
    for max in [1usize, 2, 3, 5, 8, 13] {
        let truncated = tokenizer.truncate(THAI, max);
        assert!(THAI.starts_with(&truncated), "not a prefix: {truncated:?}");
        assert!(
            tokenizer.count(&truncated) <= max,
            "budget {max} exceeded by {}",
            tokenizer.count(&truncated)
        );
        assert!(truncated.chars().count() <= total_chars);
        // Slicing at the byte length panics unless it is a char boundary.
        assert_eq!(&THAI[..truncated.len()], truncated);
        assert!(truncated.len() >= truncated.chars().count());
    }
}
