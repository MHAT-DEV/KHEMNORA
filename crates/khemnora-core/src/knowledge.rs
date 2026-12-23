//! Knowledge intelligence: shared contracts for entities, claims, bitemporal
//! validity, evidence, knowledge relations and reversible consolidation.
//!
//! Everything in this module is additive to the Phase 1-10 model. A claim is
//! an assertion with separate valid time and transaction time. It is never
//! rewritten in place: a correction closes `tx_to` on the old claim and records
//! a supersession relation to a new one, so the earlier belief stays visible.
//!
//! Similarity is not truth. The functions here produce *candidates* with
//! explicit reasons and scores; only an explicit review step confirms them.

use std::collections::BTreeSet;
use std::str::FromStr;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::db::{audit, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::validate_unit;
use crate::now_rfc3339;

// ------------------------------------------------------------------ constants

/// Maximum rows returned by one knowledge listing.
pub const MAX_KNOWLEDGE_PAGE: usize = 1000;
/// Maximum claims inspected by one bounded analysis scan.
///
/// Claims are compact rows and analysis needs a wider window than a page, so
/// this cap is separate from [`MAX_KNOWLEDGE_PAGE`]. It is still finite: a
/// vault larger than this uses repeated bounded passes.
pub const MAX_CLAIM_SCAN: usize = 10_000;
/// Default rows returned by one knowledge listing.
pub const DEFAULT_KNOWLEDGE_PAGE: usize = 100;
/// Confidence reported when a source has no recorded reliability.
///
/// The value is a neutral placeholder, always paired with an `unknown` basis by
/// [`Store::effective_source_reliability`]. It is never presented as evidence.
pub const UNKNOWN_SOURCE_RELIABILITY: f64 = 0.5;
/// Highest confidence any evidence-derived claim can reach.
pub const MAX_DERIVED_CONFIDENCE: f64 = 0.98;

// -------------------------------------------------------------- normalization

/// Map one character to its compatibility form for matching.
///
/// This is a deliberately small, dependency-free subset of Unicode
/// compatibility normalization: fullwidth ASCII and ideographic space, common
/// dash and quote variants, and zero-width format characters. Combining marks
/// are preserved, so different scripts and diacritics stay distinct.
fn compatibility_char(c: char) -> Option<char> {
    match c {
        '\u{3000}' => Some(' '),
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0),
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => Some('-'),
        '\u{2018}' | '\u{2019}' | '\u{201B}' => Some('\''),
        '\u{201C}' | '\u{201D}' | '\u{201F}' => Some('"'),
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' | '\u{2060}' => None,
        other => Some(other),
    }
}

/// Unicode-aware matching fold: compatibility forms, lowercase and whitespace.
///
/// Case conversion uses Rust's Unicode tables, so Greek, Cyrillic, Thai and
/// other scripts fold correctly. Whitespace is collapsed to one ASCII space.
/// The fold is for matching only; stored names and content are never rewritten.
pub fn fold_for_match(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        let Some(c) = compatibility_char(c) else {
            continue;
        };
        for lower in c.to_lowercase() {
            if lower.is_whitespace() {
                pending_space = !out.is_empty();
            } else {
                if pending_space {
                    out.push(' ');
                    pending_space = false;
                }
                out.push(lower);
            }
        }
    }
    out
}

/// Normalize an entity name for exact matching.
///
/// Keeps letters, digits, combining marks and single spaces; trims edge
/// punctuation so `"Acme, Inc."` and `"acme inc"` share a key. It does not
/// transliterate or translate: `"บริษัท"` and `"company"` remain different.
pub fn normalize_entity_name(name: &str) -> String {
    let folded = fold_for_match(name);
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_alphanumeric() || c.is_whitespace() || is_combining_mark(c) {
            out.push(c);
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True for Unicode combining marks (general category M).
///
/// Rust exposes no general-category API, so this covers the combining blocks
/// KHEMNORA actually stores: Latin, Cyrillic, Hebrew, Arabic, Thai, Lao, Tibetan,
/// Devanagari and the generic combining diacritical ranges.
pub fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB4..=0x0EBC
            | 0x0EC8..=0x0ECD
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F71..=0x0F7E
            | 0x0F80..=0x0F84
            | 0x093C
            | 0x094D
            | 0x0951..=0x0954
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

/// Normalize a predicate or relation label to `lowercase_snake_case`.
pub fn normalize_predicate(predicate: &str) -> String {
    let mut out = String::new();
    for c in fold_for_match(predicate).chars() {
        if c.is_alphanumeric() {
            for lower in c.to_lowercase() {
                out.push(lower);
            }
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// Normalize a unit label without assuming synonyms.
///
/// `" Employees "` and `"employees"` match; `"employee"` and `"people"` do not.
pub fn normalize_unit(unit: &str) -> String {
    fold_for_match(unit).trim().to_string()
}

/// Canonical text for a scope object: object keys sorted recursively.
pub fn canonical_scope(scope: &Value) -> String {
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut sorted = serde_json::Map::new();
                for key in keys {
                    sorted.insert(key.clone(), canonical(&map[key]));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&canonical(scope)).unwrap_or_else(|_| "{}".to_string())
}

/// Identity key of a claim for duplicate detection.
///
/// Two claims share a key when subject, predicate, polarity, object, unit and
/// scope all match after normalization. Valid time is deliberately excluded:
/// the same assertion at two times is duplicate evidence, not a new fact.
pub fn claim_content_key(
    subject: &str,
    predicate: &str,
    polarity: i8,
    object: &str,
    unit: Option<&str>,
    scope: &Value,
) -> String {
    let object = match object.trim().parse::<f64>() {
        Ok(number) if number.is_finite() => format!("{number}"),
        _ => fold_for_match(object),
    };
    format!(
        "{}|{}|{}|{}|{}|{}",
        normalize_entity_name(subject),
        normalize_predicate(predicate),
        polarity.signum(),
        object,
        unit.map(normalize_unit).unwrap_or_default(),
        canonical_scope(scope)
    )
}

/// Order a pair canonically. Symmetric relations are stored once.
pub fn canonical_pair<'a>(
    left_kind: &'a str,
    left_id: &'a str,
    right_kind: &'a str,
    right_id: &'a str,
) -> (&'a str, &'a str, &'a str, &'a str) {
    if (left_kind, left_id) <= (right_kind, right_id) {
        (left_kind, left_id, right_kind, right_id)
    } else {
        (right_kind, right_id, left_kind, left_id)
    }
}

// --------------------------------------------------------------------- time

/// A half-open validity interval `[from, to)`.
///
/// `None` means an open or unknown boundary, not "false". Callers that need to
/// distinguish unknown from unbounded must inspect the field and report it:
/// KHEMNORA never guesses a missing timestamp.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeInterval {
    pub from: Option<String>,
    pub to: Option<String>,
}

/// How two intervals relate when their bounds are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemporalRelation {
    Before,
    After,
    Overlaps,
    Contains,
    ContainedBy,
    Equal,
    /// At least one boundary is unknown, so no relation can be asserted.
    Uncertain,
}

impl TemporalRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            TemporalRelation::Before => "before",
            TemporalRelation::After => "after",
            TemporalRelation::Overlaps => "overlaps",
            TemporalRelation::Contains => "contains",
            TemporalRelation::ContainedBy => "contained_by",
            TemporalRelation::Equal => "equal",
            TemporalRelation::Uncertain => "uncertain",
        }
    }

    /// True only when the relation is proven to be disjoint.
    pub fn is_disjoint(self) -> bool {
        matches!(self, TemporalRelation::Before | TemporalRelation::After)
    }

    /// True only when the relation is proven to overlap.
    pub fn is_overlapping(self) -> bool {
        matches!(
            self,
            TemporalRelation::Overlaps
                | TemporalRelation::Contains
                | TemporalRelation::ContainedBy
                | TemporalRelation::Equal
        )
    }
}

/// Parse one RFC 3339 instant, or a date interpreted as its UTC midnight.
pub fn parse_instant(value: &str) -> Result<jiff::Timestamp> {
    let value = value.trim();
    if let Ok(parsed) = value.parse::<jiff::Timestamp>() {
        return Ok(parsed);
    }
    if let Ok(date) = value.parse::<jiff::civil::Date>() {
        if let Ok(zoned) = date.to_zoned(jiff::tz::TimeZone::UTC) {
            return Ok(zoned.timestamp());
        }
    }
    Err(KhemnoraError::Invalid(format!(
        "`{value}` is not an RFC 3339 instant or YYYY-MM-DD date"
    )))
}

impl TimeInterval {
    pub fn new(from: Option<String>, to: Option<String>) -> Result<Self> {
        let interval = Self { from, to };
        interval.validate()?;
        Ok(interval)
    }

    pub fn unbounded() -> Self {
        Self::default()
    }

    pub fn at(instant: impl Into<String>) -> Result<Self> {
        let instant = instant.into();
        parse_instant(&instant)?;
        Ok(Self {
            from: Some(instant.clone()),
            to: Some(instant),
        })
    }

    pub fn from_only(from: impl Into<String>) -> Result<Self> {
        Self::new(Some(from.into()), None)
    }

    /// Validate that both bounds parse and are ordered.
    pub fn validate(&self) -> Result<()> {
        if let Some(from) = &self.from {
            parse_instant(from)?;
        }
        if let Some(to) = &self.to {
            parse_instant(to)?;
        }
        if let (Some(from), Some(to)) = (&self.from, &self.to) {
            if parse_instant(from)? > parse_instant(to)? {
                return Err(KhemnoraError::Invalid(format!(
                    "valid_from {from} is after valid_to {to}"
                )));
            }
        }
        Ok(())
    }

    /// True when neither boundary is known.
    pub fn is_fully_unknown(&self) -> bool {
        self.from.is_none() && self.to.is_none()
    }

    /// True when exactly one boundary is known.
    pub fn is_partially_known(&self) -> bool {
        self.from.is_some() != self.to.is_some()
    }

    /// Whether `at` lies inside the interval.
    ///
    /// `Some(false)` needs a known bound that excludes the instant. With no
    /// known bound the answer is `None` (unknown), never `Some(true)`.
    pub fn contains(&self, at: &str) -> Result<Option<bool>> {
        let at = parse_instant(at)?;
        if let Some(from) = &self.from {
            if at < parse_instant(from)? {
                return Ok(Some(false));
            }
        }
        if let Some(to) = &self.to {
            if at >= parse_instant(to)? {
                return Ok(Some(false));
            }
        }
        if self.from.is_none() && self.to.is_none() {
            return Ok(None);
        }
        Ok(Some(true))
    }

    /// Proven overlap, proven disjointness, or uncertainty.
    ///
    /// Half-open intervals: `[a, b)` and `[b, c)` are disjoint.
    pub fn overlaps(&self, other: &Self) -> Result<Option<bool>> {
        if let (Some(to), Some(from)) = (&self.to, &other.from) {
            if parse_instant(to)? <= parse_instant(from)? {
                return Ok(Some(false));
            }
        }
        if let (Some(from), Some(to)) = (&self.from, &other.to) {
            if parse_instant(from)? >= parse_instant(to)? {
                return Ok(Some(false));
            }
        }
        // One side bounded on both ends and the other bounded on at least one
        // end is enough to prove a non-empty intersection only when the known
        // bounds interleave. Without a shared bound, stay uncertain.
        let shared_bound = self.from.is_some() && other.from.is_some()
            || self.from.is_some() && other.to.is_some()
            || self.to.is_some() && other.from.is_some()
            || self.to.is_some() && other.to.is_some();
        if shared_bound {
            Ok(Some(true))
        } else {
            Ok(None)
        }
    }

    /// Classify the relation to another interval.
    ///
    /// A fully unknown interval never equals another one: two missing
    /// timestamps are not evidence that the facts were valid at the same time.
    pub fn relation_to(&self, other: &Self) -> Result<TemporalRelation> {
        if self.is_fully_unknown() || other.is_fully_unknown() {
            return Ok(TemporalRelation::Uncertain);
        }
        if self == other {
            return Ok(TemporalRelation::Equal);
        }
        match self.overlaps(other)? {
            Some(false) => {
                if let Some(to) = &self.to {
                    if let Some(from) = &other.from {
                        if parse_instant(to)? <= parse_instant(from)? {
                            return Ok(TemporalRelation::Before);
                        }
                    }
                }
                if let Some(from) = &self.from {
                    if let Some(to) = &other.to {
                        if parse_instant(from)? >= parse_instant(to)? {
                            return Ok(TemporalRelation::After);
                        }
                    }
                }
                Ok(TemporalRelation::Uncertain)
            }
            Some(true) => {
                let self_contains = match (&self.from, &self.to, &other.from, &other.to) {
                    (Some(sf), Some(st), Some(of), Some(ot)) => {
                        parse_instant(sf)? <= parse_instant(of)?
                            && parse_instant(st)? >= parse_instant(ot)?
                    }
                    _ => false,
                };
                let other_contains = match (&self.from, &self.to, &other.from, &other.to) {
                    (Some(sf), Some(st), Some(of), Some(ot)) => {
                        parse_instant(of)? <= parse_instant(sf)?
                            && parse_instant(ot)? >= parse_instant(st)?
                    }
                    _ => false,
                };
                if self_contains && other_contains {
                    Ok(TemporalRelation::Equal)
                } else if self_contains {
                    Ok(TemporalRelation::Contains)
                } else if other_contains {
                    Ok(TemporalRelation::ContainedBy)
                } else {
                    Ok(TemporalRelation::Overlaps)
                }
            }
            None => Ok(TemporalRelation::Uncertain),
        }
    }
}

// -------------------------------------------------------------------- claims

/// Lifecycle of a claim row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    /// Believed now (no transaction-time end).
    Asserted,
    /// Replaced by a supported correction.
    Superseded,
    /// Withdrawn without a replacement.
    Retracted,
    /// Reviewed and rejected as not knowledge.
    Rejected,
}

impl ClaimStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ClaimStatus::Asserted => "asserted",
            ClaimStatus::Superseded => "superseded",
            ClaimStatus::Retracted => "retracted",
            ClaimStatus::Rejected => "rejected",
        }
    }
}

impl FromStr for ClaimStatus {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "asserted" => Ok(ClaimStatus::Asserted),
            "superseded" => Ok(ClaimStatus::Superseded),
            "retracted" => Ok(ClaimStatus::Retracted),
            "rejected" => Ok(ClaimStatus::Rejected),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown claim status `{other}`"
            ))),
        }
    }
}

impl std::fmt::Display for ClaimStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One stored subject-predicate-object assertion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub id: String,
    pub memory_id: Option<String>,
    pub subject_entity_id: Option<String>,
    pub subject_text: String,
    pub predicate: String,
    pub object_text: String,
    pub object_entity_id: Option<String>,
    pub object_number: Option<f64>,
    pub object_unit: Option<String>,
    /// `1` asserts the statement, `-1` asserts its negation.
    pub polarity: i8,
    /// Extra qualifiers (project, region, population, ...) compared verbatim.
    pub scope: Value,
    pub valid: TimeInterval,
    pub tx_from: String,
    pub tx_to: Option<String>,
    /// `None` means no explicit evidence supports a number yet.
    pub confidence: Option<f64>,
    pub confidence_basis: Value,
    pub status: ClaimStatus,
    pub superseded_by: Option<String>,
    pub content_key: String,
    pub created_at: String,
    pub updated_at: String,
    pub metadata: Value,
}

impl Claim {
    /// Transaction-time interval: when KHEMNORA held this belief.
    pub fn transaction_interval(&self) -> TimeInterval {
        TimeInterval {
            from: Some(self.tx_from.clone()),
            to: self.tx_to.clone(),
        }
    }

    /// True when the belief has not been closed.
    pub fn is_current(&self) -> bool {
        self.tx_to.is_none() && self.status == ClaimStatus::Asserted
    }

    /// Whether this claim was believed and valid at `at` (one instant for both
    /// timelines). Unknown boundaries are returned as `None`.
    pub fn state_at(&self, at: &str) -> Result<Option<bool>> {
        let valid = self.valid.contains(at)?;
        let tx = self.transaction_interval().contains(at)?;
        Ok(match (valid, tx) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        })
    }
}

/// Input for recording a claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewClaim {
    pub memory_id: Option<String>,
    pub subject_entity_id: Option<String>,
    pub subject_text: String,
    pub predicate: String,
    pub object_text: String,
    pub object_entity_id: Option<String>,
    pub object_number: Option<f64>,
    pub object_unit: Option<String>,
    pub polarity: i8,
    pub scope: Value,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub confidence: Option<f64>,
    pub metadata: Value,
}

impl NewClaim {
    pub fn new(
        subject: impl Into<String>,
        predicate: impl Into<String>,
        object: impl Into<String>,
    ) -> Self {
        Self {
            memory_id: None,
            subject_entity_id: None,
            subject_text: subject.into(),
            predicate: predicate.into(),
            object_text: object.into(),
            object_entity_id: None,
            object_number: None,
            object_unit: None,
            polarity: 1,
            scope: Value::Object(Default::default()),
            valid_from: None,
            valid_to: None,
            confidence: None,
            metadata: Value::Object(Default::default()),
        }
    }

    pub fn with_memory(mut self, memory_id: impl Into<String>) -> Self {
        self.memory_id = Some(memory_id.into());
        self
    }

    pub fn with_entity_subject(mut self, entity_id: impl Into<String>) -> Self {
        self.subject_entity_id = Some(entity_id.into());
        self
    }

    pub fn with_entity_object(mut self, entity_id: impl Into<String>) -> Self {
        self.object_entity_id = Some(entity_id.into());
        self
    }

    pub fn with_number(mut self, number: f64, unit: impl Into<String>) -> Self {
        self.object_number = Some(number);
        self.object_unit = Some(unit.into());
        self
    }

    pub fn with_validity(mut self, from: Option<String>, to: Option<String>) -> Self {
        self.valid_from = from;
        self.valid_to = to;
        self
    }

    /// Validated, normalized fields shared by insertion and preview.
    pub fn validated(&self) -> Result<ValidatedClaim> {
        let subject_text = self.subject_text.trim().to_string();
        let predicate = normalize_predicate(&self.predicate);
        let object_text = self.object_text.trim().to_string();
        if subject_text.is_empty() {
            return Err(KhemnoraError::Invalid(
                "claim subject cannot be empty".to_string(),
            ));
        }
        if predicate.is_empty() {
            return Err(KhemnoraError::Invalid(
                "claim predicate cannot be empty".to_string(),
            ));
        }
        if object_text.is_empty() {
            return Err(KhemnoraError::Invalid(
                "claim object cannot be empty".to_string(),
            ));
        }
        if self.polarity != 1 && self.polarity != -1 {
            return Err(KhemnoraError::Invalid(
                "claim polarity must be 1 or -1".to_string(),
            ));
        }
        if let Some(number) = self.object_number {
            if !number.is_finite() {
                return Err(KhemnoraError::Invalid(
                    "claim object number must be finite".to_string(),
                ));
            }
        }
        let object_unit = self
            .object_unit
            .as_deref()
            .map(normalize_unit)
            .filter(|unit| !unit.is_empty());
        let valid = TimeInterval::new(self.valid_from.clone(), self.valid_to.clone())?;
        if let Some(confidence) = self.confidence {
            validate_unit("claim confidence", confidence)?;
        }
        let content_key = claim_content_key(
            &subject_text,
            &predicate,
            self.polarity,
            &object_text,
            object_unit.as_deref(),
            &self.scope,
        );
        Ok(ValidatedClaim {
            subject_key: normalize_entity_name(&subject_text),
            subject_text,
            predicate,
            object_text,
            object_unit,
            valid,
            content_key,
        })
    }
}

/// Normalized claim fields.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedClaim {
    pub subject_text: String,
    /// Folded subject name used for matching.
    pub subject_key: String,
    pub predicate: String,
    pub object_text: String,
    pub object_unit: Option<String>,
    pub valid: TimeInterval,
    pub content_key: String,
}

pub(crate) const CLAIM_COLUMNS: &str =
    "id, memory_id, subject_entity_id, subject_text, subject_key, \
     predicate, object_text, object_entity_id, object_number, object_unit, polarity, scope_json, \
     valid_from, valid_to, tx_from, tx_to, confidence, confidence_basis_json, status, \
     superseded_by, content_key, created_at, updated_at, metadata_json";

pub(crate) fn claim_from_row(row: &Row<'_>) -> rusqlite::Result<Claim> {
    let scope_json: String = row.get(11)?;
    let status: String = row.get(18)?;
    let basis_json: String = row.get(17)?;
    let metadata_json: String = row.get(23)?;
    Ok(Claim {
        id: row.get(0)?,
        memory_id: row.get(1)?,
        subject_entity_id: row.get(2)?,
        subject_text: row.get(3)?,
        predicate: row.get(5)?,
        object_text: row.get(6)?,
        object_entity_id: row.get(7)?,
        object_number: row.get(8)?,
        object_unit: row.get(9)?,
        polarity: row.get(10)?,
        scope: serde_json::from_str(&scope_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                11,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        valid: TimeInterval {
            from: row.get(12)?,
            to: row.get(13)?,
        },
        tx_from: row.get(14)?,
        tx_to: row.get(15)?,
        confidence: row.get(16)?,
        confidence_basis: serde_json::from_str(&basis_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                17,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status: ClaimStatus::from_str(&status).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                18,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        superseded_by: row.get(19)?,
        content_key: row.get(20)?,
        created_at: row.get(21)?,
        updated_at: row.get(22)?,
        metadata: serde_json::from_str(&metadata_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                23,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
    })
}

fn read_claim(conn: &Connection, id: &str) -> Result<Option<Claim>> {
    let sql = format!("SELECT {CLAIM_COLUMNS} FROM claims WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.query_row([id], claim_from_row).optional()?)
}

// ---------------------------------------------------------------- evidence

/// Recorded reliability for one source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceReliability {
    pub source_key: String,
    pub reliability: f64,
    pub basis: String,
    pub evidence_count: i64,
    pub updated_at: String,
}

/// Evidence attached to a claim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimEvidence {
    pub id: i64,
    pub claim_id: String,
    pub memory_source_id: Option<i64>,
    pub document_id: Option<String>,
    pub locator: Option<String>,
    pub quote: Option<String>,
    pub source_reliability: Option<f64>,
    pub reliability_basis: String,
    pub created_at: String,
}

/// One reliability input to confidence evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceReliability {
    /// `None` when the source has no recorded reliability.
    pub reliability: Option<f64>,
    pub basis: String,
}

/// Inputs to deterministic claim confidence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaimConfidenceInputs {
    /// Confidence recorded on the originating memory or supplied explicitly.
    pub base_confidence: Option<f64>,
    pub reliabilities: Vec<EvidenceReliability>,
    pub corroborating_sources: u32,
    pub contradicting_sources: u32,
    pub independently_verified: bool,
}

/// Explainable confidence result.
///
/// `value` is `None` when no numeric evidence exists. Missing evidence is
/// reported in `unknowns`; it is never silently replaced by certainty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimConfidence {
    pub value: Option<f64>,
    pub reasons: Vec<String>,
    pub unknowns: Vec<String>,
}

/// Evaluate claim confidence from explicit evidence.
///
/// Rules, in order:
/// 1. With no base confidence and no known source reliability, the result is
///    unknown (`None`): counts alone do not establish a number.
/// 2. Prior and reliability are blended `0.6 / 0.4`.
/// 3. Corroboration adds `0.1 * (1 - exp(-n/2))`, with diminishing returns.
/// 4. Each contradiction subtracts `0.15`, at most two.
/// 5. Independent verification raises the floor to `0.7`.
/// 6. Unknown reliability caps the result at `0.75`; otherwise the cap is
///    [`MAX_DERIVED_CONFIDENCE`].
pub fn evaluate_claim_confidence(inputs: &ClaimConfidenceInputs) -> ClaimConfidence {
    let mut reasons = Vec::new();
    let mut unknowns = Vec::new();

    if let Some(base) = inputs.base_confidence {
        reasons.push(format!("base confidence {base:.3}"));
    } else {
        unknowns.push("no base confidence".to_string());
    }

    let mut known = Vec::new();
    for evidence in &inputs.reliabilities {
        match evidence.reliability {
            Some(value) => {
                known.push(value.clamp(0.0, 1.0));
                reasons.push(format!(
                    "source reliability {value:.3} ({})",
                    evidence.basis
                ));
            }
            None => unknowns.push(format!("source reliability unknown ({})", evidence.basis)),
        }
    }

    if inputs.base_confidence.is_none() && known.is_empty() {
        return ClaimConfidence {
            value: None,
            reasons,
            unknowns,
        };
    }

    let reliability = if known.is_empty() {
        unknowns.push("no known source reliability; neutral 0.5 assumed".to_string());
        UNKNOWN_SOURCE_RELIABILITY
    } else {
        known.iter().sum::<f64>() / known.len() as f64
    };
    let prior = inputs
        .base_confidence
        .map(|value| value.clamp(0.0, 1.0))
        .unwrap_or(reliability);

    let mut value = prior * 0.6 + reliability * 0.4;
    let corroboration = 1.0 - (-(f64::from(inputs.corroborating_sources)) / 2.0).exp();
    if inputs.corroborating_sources > 0 {
        value += 0.1 * corroboration;
        reasons.push(format!(
            "{} corroborating source(s) add {:.3}",
            inputs.corroborating_sources,
            0.1 * corroboration
        ));
    }
    if inputs.contradicting_sources > 0 {
        let penalty = 0.15 * f64::from(inputs.contradicting_sources.min(2));
        value -= penalty;
        reasons.push(format!(
            "{} contradicting source(s) subtract {penalty:.3}",
            inputs.contradicting_sources
        ));
    }
    if inputs.independently_verified {
        value = value.max(0.7);
        reasons.push("independently verified: floor 0.700".to_string());
    }
    let cap = if unknowns.iter().any(|u| u.contains("reliability")) {
        0.75
    } else {
        MAX_DERIVED_CONFIDENCE
    };
    let clamped = value.clamp(0.0, cap);
    reasons.push(format!("result {:.3} (cap {cap:.2})", clamped));
    ClaimConfidence {
        value: Some((clamped * 10_000.0).round() / 10_000.0),
        reasons,
        unknowns,
    }
}

// -------------------------------------------------------- knowledge relations

/// What a knowledge relation connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeSubjectKind {
    Memory,
    Claim,
    Entity,
}

impl KnowledgeSubjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            KnowledgeSubjectKind::Memory => "memory",
            KnowledgeSubjectKind::Claim => "claim",
            KnowledgeSubjectKind::Entity => "entity",
        }
    }
}

impl FromStr for KnowledgeSubjectKind {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "memory" => Ok(Self::Memory),
            "claim" => Ok(Self::Claim),
            "entity" => Ok(Self::Entity),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge subject kind `{other}`"
            ))),
        }
    }
}

/// Classified relationship between two knowledge items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeRelationKind {
    /// Same underlying information, byte-identical.
    Duplicate,
    /// Same information after Unicode normalization.
    NormalizedDuplicate,
    /// High overlap that needs review; never equivalence by itself.
    NearDuplicate,
    /// Mutually incompatible within the same scope and overlapping time.
    Contradicts,
    /// A supported correction replaces an earlier belief.
    Supersedes,
    /// Facts valid at different times.
    TemporallyDistinct,
    /// Connected but not equivalent.
    Related,
    /// Evidence cannot decide.
    Uncertain,
}

impl KnowledgeRelationKind {
    pub const ALL: [KnowledgeRelationKind; 8] = [
        KnowledgeRelationKind::Duplicate,
        KnowledgeRelationKind::NormalizedDuplicate,
        KnowledgeRelationKind::NearDuplicate,
        KnowledgeRelationKind::Contradicts,
        KnowledgeRelationKind::Supersedes,
        KnowledgeRelationKind::TemporallyDistinct,
        KnowledgeRelationKind::Related,
        KnowledgeRelationKind::Uncertain,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::NormalizedDuplicate => "normalized_duplicate",
            Self::NearDuplicate => "near_duplicate",
            Self::Contradicts => "contradicts",
            Self::Supersedes => "supersedes",
            Self::TemporallyDistinct => "temporally_distinct",
            Self::Related => "related",
            Self::Uncertain => "uncertain",
        }
    }

    /// Relations where argument order carries no meaning.
    pub fn is_symmetric(self) -> bool {
        matches!(
            self,
            Self::Duplicate
                | Self::NormalizedDuplicate
                | Self::NearDuplicate
                | Self::Contradicts
                | Self::Related
                | Self::Uncertain
        )
    }

    /// Relations that must never be treated as equivalence.
    pub fn is_advisory(self) -> bool {
        matches!(self, Self::NearDuplicate | Self::Related | Self::Uncertain)
    }
}

impl FromStr for KnowledgeRelationKind {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "duplicate" => Ok(Self::Duplicate),
            "normalized_duplicate" => Ok(Self::NormalizedDuplicate),
            "near_duplicate" => Ok(Self::NearDuplicate),
            "contradicts" => Ok(Self::Contradicts),
            "supersedes" => Ok(Self::Supersedes),
            "temporally_distinct" => Ok(Self::TemporallyDistinct),
            "related" => Ok(Self::Related),
            "uncertain" => Ok(Self::Uncertain),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge relation `{other}`"
            ))),
        }
    }
}

/// Review state of a knowledge relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationStatus {
    Candidate,
    Confirmed,
    Rejected,
}

impl RelationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Confirmed => "confirmed",
            Self::Rejected => "rejected",
        }
    }
}

impl FromStr for RelationStatus {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "candidate" => Ok(Self::Candidate),
            "confirmed" => Ok(Self::Confirmed),
            "rejected" => Ok(Self::Rejected),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown relation status `{other}`"
            ))),
        }
    }
}

/// Stored candidate or reviewed relation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeRelation {
    pub id: String,
    pub left_kind: KnowledgeSubjectKind,
    pub left_id: String,
    pub right_kind: KnowledgeSubjectKind,
    pub right_id: String,
    pub relation: KnowledgeRelationKind,
    pub score: f64,
    pub reasons: Vec<String>,
    pub status: RelationStatus,
    pub created_at: String,
    pub reviewed_at: Option<String>,
    pub reviewed_by: Option<String>,
}

/// Input for recording a relation candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewKnowledgeRelation {
    pub left_kind: KnowledgeSubjectKind,
    pub left_id: String,
    pub right_kind: KnowledgeSubjectKind,
    pub right_id: String,
    pub relation: KnowledgeRelationKind,
    pub score: f64,
    pub reasons: Vec<String>,
}

impl NewKnowledgeRelation {
    pub fn new(
        left_kind: KnowledgeSubjectKind,
        left_id: impl Into<String>,
        right_kind: KnowledgeSubjectKind,
        right_id: impl Into<String>,
        relation: KnowledgeRelationKind,
        score: f64,
    ) -> Self {
        Self {
            left_kind,
            left_id: left_id.into(),
            right_kind,
            right_id: right_id.into(),
            relation,
            score,
            reasons: Vec::new(),
        }
    }

    pub fn with_reasons(mut self, reasons: Vec<String>) -> Self {
        self.reasons = reasons;
        self
    }
}

/// Filter for knowledge relation listings.
#[derive(Debug, Clone, Default)]
pub struct KnowledgeRelationFilter {
    pub subject_kind: Option<KnowledgeSubjectKind>,
    pub subject_id: Option<String>,
    pub relation: Option<KnowledgeRelationKind>,
    pub status: Option<RelationStatus>,
    pub limit: usize,
}

const RELATION_COLUMNS: &str = "id, left_kind, left_id, right_kind, right_id, relation, score, \
     reasons_json, status, created_at, reviewed_at, reviewed_by";

fn relation_from_row(row: &Row<'_>) -> rusqlite::Result<KnowledgeRelation> {
    let left_kind: String = row.get(1)?;
    let right_kind: String = row.get(3)?;
    let relation: String = row.get(5)?;
    let reasons_json: String = row.get(7)?;
    let status: String = row.get(8)?;
    Ok(KnowledgeRelation {
        id: row.get(0)?,
        left_kind: KnowledgeSubjectKind::from_str(&left_kind).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        left_id: row.get(2)?,
        right_kind: KnowledgeSubjectKind::from_str(&right_kind).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        right_id: row.get(4)?,
        relation: KnowledgeRelationKind::from_str(&relation).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                5,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        score: row.get(6)?,
        reasons: serde_json::from_str(&reasons_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status: RelationStatus::from_str(&status).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                8,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        created_at: row.get(9)?,
        reviewed_at: row.get(10)?,
        reviewed_by: row.get(11)?,
    })
}

// ------------------------------------------------------------ consolidation

/// What a consolidation proposal would change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationKind {
    MemoryMerge,
    EntityMerge,
    ClaimSupersede,
}

impl ConsolidationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MemoryMerge => "memory_merge",
            Self::EntityMerge => "entity_merge",
            Self::ClaimSupersede => "claim_supersede",
        }
    }
}

impl FromStr for ConsolidationKind {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "memory_merge" => Ok(Self::MemoryMerge),
            "entity_merge" => Ok(Self::EntityMerge),
            "claim_supersede" => Ok(Self::ClaimSupersede),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown consolidation kind `{other}`"
            ))),
        }
    }
}

/// Review and execution state of a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Proposed,
    Approved,
    Rejected,
    Applied,
    Reverted,
    Failed,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Applied => "applied",
            Self::Reverted => "reverted",
            Self::Failed => "failed",
        }
    }
}

impl FromStr for ProposalStatus {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "proposed" => Ok(Self::Proposed),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "applied" => Ok(Self::Applied),
            "reverted" => Ok(Self::Reverted),
            "failed" => Ok(Self::Failed),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown proposal status `{other}`"
            ))),
        }
    }
}

/// Stored consolidation proposal with its preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsolidationProposal {
    pub id: String,
    pub kind: ConsolidationKind,
    pub target_kind: KnowledgeSubjectKind,
    pub target_id: String,
    pub member_ids: Vec<String>,
    pub rationale: Option<String>,
    pub preview: Value,
    pub status: ProposalStatus,
    pub requested_by: String,
    pub created_at: String,
    pub reviewed_at: Option<String>,
    pub reviewed_by: Option<String>,
    pub applied_at: Option<String>,
    pub reverted_at: Option<String>,
}

/// Human- and machine-readable effect of applying a proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsolidationPreview {
    pub kind: ConsolidationKind,
    pub target_id: String,
    pub member_ids: Vec<String>,
    /// Concrete changes, one sentence each.
    pub effects: Vec<String>,
    /// What stays available after application.
    pub preserved: Vec<String>,
    /// Reasons the proposal cannot be applied as-is.
    pub conflicts: Vec<String>,
    /// Whether a recorded reversal exists for every applied step.
    pub reversible: bool,
}

/// One applied or reverted consolidation step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsolidationHistoryEntry {
    pub id: i64,
    pub proposal_id: String,
    pub action: String,
    pub before: Value,
    pub after: Value,
    pub actor: String,
    pub created_at: String,
}

// ------------------------------------------------------------------- jobs

/// Kind of bounded background knowledge job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeJobKind {
    IntegrityScan,
    Consolidation,
}

impl KnowledgeJobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IntegrityScan => "integrity_scan",
            Self::Consolidation => "consolidation",
        }
    }
}

impl FromStr for KnowledgeJobKind {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "integrity_scan" => Ok(Self::IntegrityScan),
            "consolidation" => Ok(Self::Consolidation),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge job kind `{other}`"
            ))),
        }
    }
}

/// Lifecycle of a background knowledge job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeJobStatus {
    Pending,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl KnowledgeJobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl FromStr for KnowledgeJobStatus {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge job status `{other}`"
            ))),
        }
    }
}

/// Resumable, bounded knowledge job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeJob {
    pub id: String,
    pub kind: KnowledgeJobKind,
    pub status: KnowledgeJobStatus,
    pub cursor: Option<String>,
    pub processed: i64,
    pub total: Option<i64>,
    pub batch_size: usize,
    pub max_batches: Option<usize>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

pub(crate) const JOB_COLUMNS: &str =
    "id, kind, status, cursor, processed, total, batch_size, max_batches, \
     last_error, created_at, updated_at, finished_at";

pub(crate) fn job_from_row(row: &Row<'_>) -> rusqlite::Result<KnowledgeJob> {
    let kind: String = row.get(1)?;
    let status: String = row.get(2)?;
    let batch_size: i64 = row.get(6)?;
    let max_batches: Option<i64> = row.get(7)?;
    Ok(KnowledgeJob {
        id: row.get(0)?,
        kind: KnowledgeJobKind::from_str(&kind).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status: KnowledgeJobStatus::from_str(&status).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        cursor: row.get(3)?,
        processed: row.get(4)?,
        total: row.get(5)?,
        batch_size: usize::try_from(batch_size).unwrap_or(1).max(1),
        max_batches: max_batches.and_then(|value| usize::try_from(value).ok()),
        last_error: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        finished_at: row.get(11)?,
    })
}

// --------------------------------------------------------------- store: claims

impl Store {
    /// Record a claim. Entity and memory references must exist.
    ///
    /// The row is inserted with `tx_from = now` and an open `tx_to`. Nothing is
    /// inferred: confidence stays `NULL` unless the caller supplied it.
    pub fn add_claim(&mut self, new: &NewClaim, actor: &str) -> Result<Claim> {
        let validated = new.validated()?;
        if let Some(memory_id) = &new.memory_id {
            if self.get_memory(memory_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
            }
        }
        for entity_id in [&new.subject_entity_id, &new.object_entity_id]
            .into_iter()
            .flatten()
        {
            if self.get_entity(entity_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("entity {entity_id}")));
            }
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let scope = serde_json::to_string(&new.scope)?;
        let metadata = serde_json::to_string(&new.metadata)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO claims (id, memory_id, subject_entity_id, subject_text, subject_key, \
             predicate, object_text, object_entity_id, object_number, object_unit, polarity, \
             scope_json, valid_from, valid_to, tx_from, tx_to, confidence, \
             confidence_basis_json, status, superseded_by, content_key, created_at, updated_at, \
             metadata_json) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL, \
             ?16, '{}', 'asserted', NULL, ?17, ?15, ?15, ?18)",
            params![
                id,
                new.memory_id,
                new.subject_entity_id,
                validated.subject_text,
                validated.subject_key,
                validated.predicate,
                validated.object_text,
                new.object_entity_id,
                new.object_number,
                validated.object_unit,
                new.polarity,
                scope,
                validated.valid.from,
                validated.valid.to,
                now,
                new.confidence,
                validated.content_key,
                metadata,
            ],
        )?;
        audit(
            &tx,
            actor,
            "claim.create",
            "claim",
            Some(&id),
            serde_json::json!({
                "memory_id": new.memory_id,
                "predicate": validated.predicate,
                "content_key": validated.content_key,
            }),
        )?;
        tx.commit()?;
        read_claim(&self.conn, &id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {id} after insert")))
    }

    pub fn get_claim(&self, id: &str) -> Result<Option<Claim>> {
        read_claim(&self.conn, id)
    }

    /// Claims recorded from one memory, newest transaction first.
    pub fn claims_for_memory(&self, memory_id: &str) -> Result<Vec<Claim>> {
        let sql = format!(
            "SELECT {CLAIM_COLUMNS} FROM claims WHERE memory_id = ?1 \
             ORDER BY tx_from DESC, id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([memory_id], claim_from_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Current claims about a subject text, optionally at one valid instant.
    pub fn claims_for_subject(
        &self,
        subject: &str,
        at: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Claim>> {
        let key = normalize_entity_name(subject);
        if key.is_empty() {
            return Err(KhemnoraError::Invalid(
                "claim subject cannot be empty".to_string(),
            ));
        }
        let sql = format!(
            "SELECT {CLAIM_COLUMNS} FROM claims WHERE subject_key = ?1 \
             AND tx_to IS NULL ORDER BY valid_from IS NULL, valid_from DESC, id LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![key, limit as i64], claim_from_row)?;
        let mut claims = Vec::new();
        for row in rows {
            let claim = row?;
            if let Some(at) = at {
                if claim.state_at(at)? == Some(false) {
                    continue;
                }
            }
            claims.push(claim);
        }
        Ok(claims)
    }

    /// List claims with an optional status, oldest first.
    pub fn list_claims(&self, status: Option<ClaimStatus>, limit: usize) -> Result<Vec<Claim>> {
        let sql = format!(
            "SELECT {CLAIM_COLUMNS} FROM claims \
             WHERE (:status IS NULL OR status = :status) \
             ORDER BY tx_from, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":status": status.map(|status| status.as_str()),
                ":limit": limit.clamp(1, MAX_CLAIM_SCAN) as i64,
            },
            claim_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Close the transaction interval of `old_id` because `new_id` replaces it.
    ///
    /// Supported correction only: both claims must exist, the old one must be
    /// current, and the two must differ in id. Valid time is *not* rewritten:
    /// the historical fact keeps its interval. A `supersedes` relation is
    /// recorded so the correction is explainable.
    pub fn supersede_claim(
        &mut self,
        old_id: &str,
        new_id: &str,
        note: Option<&str>,
        actor: &str,
    ) -> Result<Claim> {
        if old_id == new_id {
            return Err(KhemnoraError::Invalid(
                "a claim cannot supersede itself".to_string(),
            ));
        }
        let tx = self.transaction()?;
        let old = read_claim(&tx, old_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {old_id}")))?;
        let new = read_claim(&tx, new_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {new_id}")))?;
        if old.tx_to.is_some() || old.status != ClaimStatus::Asserted {
            return Err(KhemnoraError::Conflict(format!(
                "claim {old_id} is not current (status {}, tx_to {:?})",
                old.status, old.tx_to
            )));
        }
        if new.status != ClaimStatus::Asserted {
            return Err(KhemnoraError::Conflict(format!(
                "replacement claim {new_id} is not asserted"
            )));
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE claims SET tx_to = ?1, status = 'superseded', superseded_by = ?2, \
             updated_at = ?1 WHERE id = ?3",
            params![now, new_id, old_id],
        )?;
        record_relation_in_tx(
            &tx,
            &NewKnowledgeRelation::new(
                KnowledgeSubjectKind::Claim,
                old_id,
                KnowledgeSubjectKind::Claim,
                new_id,
                KnowledgeRelationKind::Supersedes,
                1.0,
            )
            .with_reasons(vec![
                "explicit correction: the replacement was reviewed and applied".to_string(),
                format!("note: {}", note.unwrap_or("none")),
            ]),
        )?;
        audit(
            &tx,
            actor,
            "claim.supersede",
            "claim",
            Some(old_id),
            serde_json::json!({ "superseded_by": new_id, "note": note }),
        )?;
        tx.commit()?;
        self.get_claim(old_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {old_id} after supersede")))
    }

    /// Undo one explicit claim supersession.
    ///
    /// The superseded claim becomes current again and the recorded
    /// `supersedes` relation is marked rejected with the reviewing actor. The
    /// closure that was undone stays in the audit log: nothing is deleted and
    /// no claim row is rewritten into a different claim.
    ///
    /// It refuses when the replacement is no longer current. Undo the later
    /// change first, so two branches never become current at once by accident.
    pub fn undo_claim_supersession(
        &mut self,
        id: &str,
        actor: &str,
        note: Option<&str>,
    ) -> Result<Claim> {
        let tx = self.transaction()?;
        let claim =
            read_claim(&tx, id)?.ok_or_else(|| KhemnoraError::NotFound(format!("claim {id}")))?;
        if claim.status != ClaimStatus::Superseded {
            return Err(KhemnoraError::Conflict(format!(
                "claim {id} is not superseded (status {})",
                claim.status
            )));
        }
        let replacement_id = claim.superseded_by.clone().ok_or_else(|| {
            KhemnoraError::Conflict(format!("claim {id} has no recorded supersession to undo"))
        })?;
        let replacement = read_claim(&tx, &replacement_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {replacement_id}")))?;
        if !replacement.is_current() {
            return Err(KhemnoraError::Conflict(format!(
                "replacement claim {replacement_id} is no longer current; undo its later change first"
            )));
        }

        let now = now_rfc3339();
        tx.execute(
            "UPDATE claims SET status = 'asserted', tx_to = NULL, superseded_by = NULL, \
             updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        let reviewed = tx.execute(
            "UPDATE knowledge_relations SET status = 'rejected', reviewed_at = ?1, \
             reviewed_by = ?2 WHERE left_kind = 'claim' AND left_id = ?3 \
             AND right_kind = 'claim' AND right_id = ?4 AND relation = 'supersedes'",
            params![now, actor, id, replacement_id],
        )?;
        audit(
            &tx,
            actor,
            "claim.undo_supersede",
            "claim",
            Some(id),
            serde_json::json!({
                "superseded_by": replacement_id,
                "note": note,
                "relation_marked_rejected": reviewed,
            }),
        )?;
        tx.commit()?;
        self.get_claim(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {id} after undo")))
    }

    /// Full supersession history for one claim, oldest first.
    ///
    /// It walks the recorded chain back to the root and then forward, bounded
    /// to 64 versions. Both the live `superseded_by` pointer and reviewed or
    /// rejected `supersedes` relations are followed, so an undone correction
    /// still leaves its history inspectable. Rows are returned unchanged: each
    /// version keeps its own validity, status and transaction interval.
    pub fn claim_history(&self, id: &str) -> Result<Vec<Claim>> {
        const MAX_HISTORY: usize = 64;
        let mut root = self
            .get_claim(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {id}")))?;

        // Directed (earlier, later) edges. A supersession is recorded twice
        // during its live period and once in the relation after an undo; the
        // set removes the duplicates.
        let mut edges: BTreeSet<(String, String)> = BTreeSet::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, superseded_by FROM claims WHERE superseded_by IS NOT NULL \
                 ORDER BY tx_from, id LIMIT 4096",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                edges.insert(row?);
            }
        }
        {
            let mut stmt = self.conn.prepare(
                "SELECT left_id, right_id FROM knowledge_relations \
                 WHERE relation = 'supersedes' AND left_kind = 'claim' \
                 AND right_kind = 'claim' AND status IN ('confirmed', 'rejected') \
                 ORDER BY created_at, id LIMIT 4096",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                edges.insert(row?);
            }
        }

        // Back to the root. The set only guards the backward walk; the forward
        // walk must be able to include the claim we started from.
        let mut backward_seen = BTreeSet::new();
        backward_seen.insert(root.id.clone());
        for _ in 0..MAX_HISTORY {
            let Some((predecessor, _)) = edges.iter().find(|(_, later)| *later == root.id) else {
                break;
            };
            if !backward_seen.insert(predecessor.clone()) {
                break;
            }
            match self.get_claim(predecessor)? {
                Some(claim) => root = claim,
                None => break,
            }
        }

        let mut forward_seen = BTreeSet::new();
        forward_seen.insert(root.id.clone());
        let mut history = vec![root];
        while history.len() < MAX_HISTORY {
            let current = history
                .last()
                .map(|claim| claim.id.clone())
                .unwrap_or_default();
            let Some((_, next_id)) = edges.iter().find(|(earlier, _)| *earlier == current) else {
                break;
            };
            if !forward_seen.insert(next_id.clone()) {
                break;
            }
            match self.get_claim(next_id)? {
                Some(claim) => history.push(claim),
                None => break,
            }
        }
        Ok(history)
    }

    /// Withdraw a claim without a replacement. The row and its evidence stay.
    pub fn retract_claim(&mut self, id: &str, reason: &str, actor: &str) -> Result<Claim> {
        if reason.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "retraction reason cannot be empty".to_string(),
            ));
        }
        let tx = self.transaction()?;
        let claim =
            read_claim(&tx, id)?.ok_or_else(|| KhemnoraError::NotFound(format!("claim {id}")))?;
        if claim.tx_to.is_some() || claim.status != ClaimStatus::Asserted {
            return Err(KhemnoraError::Conflict(format!(
                "claim {id} is not current"
            )));
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE claims SET tx_to = ?1, status = 'retracted', updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        audit(
            &tx,
            actor,
            "claim.retract",
            "claim",
            Some(id),
            serde_json::json!({ "reason": reason }),
        )?;
        tx.commit()?;
        self.get_claim(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {id} after retract")))
    }

    // -------------------------------------------------------------- evidence

    /// Attach evidence to a claim. Unknown reliability stays `NULL`.
    pub fn add_claim_evidence(
        &mut self,
        claim_id: &str,
        memory_source_id: Option<i64>,
        document_id: Option<&str>,
        locator: Option<&str>,
        quote: Option<&str>,
        actor: &str,
    ) -> Result<ClaimEvidence> {
        let claim = self
            .get_claim(claim_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {claim_id}")))?;
        let (source_key, reliability, basis) = if let Some(source_id) = memory_source_id {
            let found: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT memory_id, document_id FROM memory_sources WHERE id = ?1",
                    [source_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let (memory_id, _) = found
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory source {source_id}")))?;
            if Some(memory_id.as_str()) != claim.memory_id.as_deref() && claim.memory_id.is_some() {
                return Err(KhemnoraError::Conflict(format!(
                    "memory source {source_id} does not belong to claim memory"
                )));
            }
            let key = document_id
                .map(|id| format!("document:{id}"))
                .unwrap_or_else(|| format!("memory:{memory_id}"));
            let (reliability, basis) = self.effective_source_reliability(&key)?;
            (key, reliability, basis)
        } else if let Some(document_id) = document_id {
            if self.get_document(document_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("document {document_id}")));
            }
            let key = format!("document:{document_id}");
            let (reliability, basis) = self.effective_source_reliability(&key)?;
            (key, reliability, basis)
        } else {
            ("unattributed".to_string(), None, "unknown".to_string())
        };

        let now = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO claim_evidence (claim_id, memory_source_id, document_id, locator, \
             quote, source_reliability, reliability_basis, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                claim_id,
                memory_source_id,
                document_id,
                locator,
                quote,
                reliability,
                basis,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        audit(
            &tx,
            actor,
            "claim.evidence.attach",
            "claim",
            Some(claim_id),
            serde_json::json!({
                "evidence_id": id,
                "source_key": source_key,
                "reliability": reliability,
                "basis": basis,
            }),
        )?;
        tx.commit()?;
        Ok(ClaimEvidence {
            id,
            claim_id: claim_id.to_string(),
            memory_source_id,
            document_id: document_id.map(str::to_string),
            locator: locator.map(str::to_string),
            quote: quote.map(str::to_string),
            source_reliability: reliability,
            reliability_basis: basis,
            created_at: now,
        })
    }

    /// Evidence rows for a claim, oldest first.
    pub fn claim_evidence(&self, claim_id: &str) -> Result<Vec<ClaimEvidence>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, claim_id, memory_source_id, document_id, locator, quote, \
             source_reliability, reliability_basis, created_at FROM claim_evidence \
             WHERE claim_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([claim_id], |row| {
            Ok(ClaimEvidence {
                id: row.get(0)?,
                claim_id: row.get(1)?,
                memory_source_id: row.get(2)?,
                document_id: row.get(3)?,
                locator: row.get(4)?,
                quote: row.get(5)?,
                source_reliability: row.get(6)?,
                reliability_basis: row.get(7)?,
                created_at: row.get(8)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Record or replace the reliability of one source.
    pub fn set_source_reliability(
        &mut self,
        source_key: &str,
        reliability: f64,
        basis: &str,
        evidence_count: i64,
        actor: &str,
    ) -> Result<SourceReliability> {
        if source_key.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "source key cannot be empty".to_string(),
            ));
        }
        validate_unit("source reliability", reliability)?;
        if basis.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "reliability basis cannot be empty: unstated reliability is not evidence"
                    .to_string(),
            ));
        }
        if evidence_count < 0 {
            return Err(KhemnoraError::Invalid(
                "evidence count cannot be negative".to_string(),
            ));
        }
        let now = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO source_reliability (source_key, reliability, basis, evidence_count, \
             updated_at) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(source_key) DO UPDATE SET reliability = excluded.reliability, \
             basis = excluded.basis, evidence_count = excluded.evidence_count, \
             updated_at = excluded.updated_at",
            params![
                source_key.trim(),
                reliability,
                basis.trim(),
                evidence_count,
                now
            ],
        )?;
        audit(
            &tx,
            actor,
            "source.reliability.set",
            "source",
            Some(source_key.trim()),
            serde_json::json!({
                "reliability": reliability,
                "basis": basis.trim(),
                "evidence_count": evidence_count,
            }),
        )?;
        tx.commit()?;
        Ok(SourceReliability {
            source_key: source_key.trim().to_string(),
            reliability,
            basis: basis.trim().to_string(),
            evidence_count,
            updated_at: now,
        })
    }

    /// Stored reliability for a source, or `None` when unrecorded.
    pub fn source_reliability(&self, source_key: &str) -> Result<Option<SourceReliability>> {
        let found = self
            .conn
            .query_row(
                "SELECT source_key, reliability, basis, evidence_count, updated_at \
                 FROM source_reliability WHERE source_key = ?1",
                [source_key],
                |row| {
                    Ok(SourceReliability {
                        source_key: row.get(0)?,
                        reliability: row.get(1)?,
                        basis: row.get(2)?,
                        evidence_count: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// Reliability used for a source plus its basis.
    ///
    /// Unrecorded sources return `(None, "unknown")`: a neutral number is never
    /// invented here, and callers must keep the unknown visible.
    pub fn effective_source_reliability(&self, source_key: &str) -> Result<(Option<f64>, String)> {
        Ok(match self.source_reliability(source_key)? {
            Some(record) => (Some(record.reliability), record.basis),
            None => (None, "unknown".to_string()),
        })
    }

    /// Confidence inputs derived from stored claim evidence.
    pub fn claim_confidence_inputs(&self, claim_id: &str) -> Result<ClaimConfidenceInputs> {
        let claim = self
            .get_claim(claim_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("claim {claim_id}")))?;
        let evidence = self.claim_evidence(claim_id)?;
        let reliabilities = evidence
            .iter()
            .map(|row| EvidenceReliability {
                reliability: row.source_reliability,
                basis: row.reliability_basis.clone(),
            })
            .collect();
        let base_confidence = match &claim.memory_id {
            Some(memory_id) => self.get_memory(memory_id)?.map(|memory| memory.confidence),
            None => claim.confidence,
        };
        Ok(ClaimConfidenceInputs {
            base_confidence,
            reliabilities,
            corroborating_sources: evidence
                .iter()
                .filter(|row| row.source_reliability.is_some())
                .count()
                .saturating_sub(1) as u32,
            contradicting_sources: 0,
            independently_verified: false,
        })
    }

    // --------------------------------------------------------------- relations

    /// Record a relation candidate.
    ///
    /// Symmetric relations are stored in canonical id order, so the same pair
    /// cannot appear twice. An existing confirmed or rejected relation is
    /// returned unchanged; only candidates update their score and reasons.
    pub fn record_knowledge_relation(
        &mut self,
        new: &NewKnowledgeRelation,
    ) -> Result<KnowledgeRelation> {
        if new.left_kind == new.right_kind && new.left_id == new.right_id {
            return Err(KhemnoraError::Invalid(
                "a knowledge relation cannot connect an item to itself".to_string(),
            ));
        }
        validate_unit("relation score", new.score)?;
        let tx = self.transaction()?;
        validate_subject_exists(&tx, new.left_kind, &new.left_id)?;
        validate_subject_exists(&tx, new.right_kind, &new.right_id)?;
        let relation = record_relation_in_tx(&tx, new)?;
        tx.commit()?;
        Ok(relation)
    }

    /// Relations touching one item, in either direction.
    pub fn knowledge_relations_for(
        &self,
        kind: KnowledgeSubjectKind,
        id: &str,
        filter: &KnowledgeRelationFilter,
    ) -> Result<Vec<KnowledgeRelation>> {
        let mut filter = filter.clone();
        filter.subject_kind = Some(kind);
        filter.subject_id = Some(id.to_string());
        self.list_knowledge_relations(&filter)
    }

    /// List relations with optional subject, relation and status filters.
    ///
    /// A subject kind and id must be supplied together or not at all.
    pub fn list_knowledge_relations(
        &self,
        filter: &KnowledgeRelationFilter,
    ) -> Result<Vec<KnowledgeRelation>> {
        if filter.subject_kind.is_some() != filter.subject_id.is_some() {
            return Err(KhemnoraError::Invalid(
                "subject kind and subject id must be supplied together".to_string(),
            ));
        }
        let limit = if filter.limit == 0 {
            DEFAULT_KNOWLEDGE_PAGE
        } else {
            filter.limit.min(MAX_KNOWLEDGE_PAGE)
        };
        let sql = format!(
            "SELECT {RELATION_COLUMNS} FROM knowledge_relations \
             WHERE (:scoped = 0 OR (left_kind = :kind AND left_id = :id) \
                 OR (right_kind = :kind AND right_id = :id)) \
               AND (:relation IS NULL OR relation = :relation) \
               AND (:status IS NULL OR status = :status) \
             ORDER BY score DESC, created_at DESC, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":scoped": if filter.subject_kind.is_some() { 1i64 } else { 0i64 },
                ":kind": filter.subject_kind.map(|kind| kind.as_str()),
                ":id": filter.subject_id.as_deref(),
                ":relation": filter.relation.map(|relation| relation.as_str()),
                ":status": filter.status.map(|status| status.as_str()),
                ":limit": limit as i64,
            },
            relation_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Review a candidate relation. Only `candidate` rows can be reviewed.
    pub fn review_knowledge_relation(
        &mut self,
        id: &str,
        status: RelationStatus,
        actor: &str,
    ) -> Result<KnowledgeRelation> {
        if status == RelationStatus::Candidate {
            return Err(KhemnoraError::Invalid(
                "review must confirm or reject a relation".to_string(),
            ));
        }
        let tx = self.transaction()?;
        let current = read_relation(&tx, id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("knowledge relation {id}")))?;
        if current.status != RelationStatus::Candidate {
            return Err(KhemnoraError::Conflict(format!(
                "relation {id} is already {}",
                current.status.as_str()
            )));
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE knowledge_relations SET status = ?1, reviewed_at = ?2, reviewed_by = ?3 \
             WHERE id = ?4",
            params![status.as_str(), now, actor, id],
        )?;
        audit(
            &tx,
            actor,
            "knowledge.relation.review",
            "knowledge_relation",
            Some(id),
            serde_json::json!({
                "relation": current.relation.as_str(),
                "status": status.as_str(),
            }),
        )?;
        tx.commit()?;
        read_relation(&self.conn, id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("relation {id} after review")))
    }

    // ----------------------------------------------------------- proposals

    /// Store a consolidation proposal. Nothing is applied by this call.
    pub fn create_consolidation_proposal(
        &mut self,
        new: &NewConsolidationProposal,
    ) -> Result<ConsolidationProposal> {
        if new.member_ids.is_empty() {
            return Err(KhemnoraError::Invalid(
                "a consolidation proposal needs at least one member".to_string(),
            ));
        }
        if new.member_ids.iter().any(|id| id == &new.target_id) {
            return Err(KhemnoraError::Invalid(
                "the target cannot also be a member".to_string(),
            ));
        }
        if new.requested_by.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "proposal requester cannot be empty".to_string(),
            ));
        }
        validate_subject_exists(&self.conn, new.target_kind, &new.target_id)?;
        for member in &new.member_ids {
            validate_subject_exists(&self.conn, new.target_kind, member)?;
        }
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let preview = serde_json::to_string(&new.preview)?;
        let members = serde_json::to_string(&new.member_ids)?;
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO consolidation_proposals (id, kind, target_kind, target_id, \
             member_ids_json, rationale, preview_json, status, requested_by, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'proposed', ?8, ?9)",
            params![
                id,
                new.kind.as_str(),
                new.target_kind.as_str(),
                new.target_id,
                members,
                new.rationale,
                preview,
                new.requested_by,
                now
            ],
        )?;
        audit(
            &tx,
            &new.requested_by,
            "consolidation.propose",
            "consolidation",
            Some(&id),
            serde_json::json!({
                "kind": new.kind.as_str(),
                "target": new.target_id,
                "members": new.member_ids,
            }),
        )?;
        tx.commit()?;
        self.get_consolidation_proposal(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id} after insert")))
    }

    pub fn get_consolidation_proposal(&self, id: &str) -> Result<Option<ConsolidationProposal>> {
        let sql = format!("SELECT {PROPOSAL_COLUMNS} FROM consolidation_proposals WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        Ok(stmt.query_row([id], proposal_from_row).optional()?)
    }

    pub fn list_consolidation_proposals(
        &self,
        status: Option<ProposalStatus>,
        limit: usize,
    ) -> Result<Vec<ConsolidationProposal>> {
        let sql = format!(
            "SELECT {PROPOSAL_COLUMNS} FROM consolidation_proposals \
             WHERE (:status IS NULL OR status = :status) \
             ORDER BY created_at DESC, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::named_params! {
                ":status": status.map(|status| status.as_str()),
                ":limit": limit.clamp(1, MAX_KNOWLEDGE_PAGE) as i64,
            },
            proposal_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Approve or reject a proposed consolidation. Applied proposals cannot be
    /// reviewed again.
    pub fn review_consolidation_proposal(
        &mut self,
        id: &str,
        approve: bool,
        actor: &str,
    ) -> Result<ConsolidationProposal> {
        let tx = self.transaction()?;
        let current = read_proposal(&tx, id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))?;
        if current.status != ProposalStatus::Proposed {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {id} is {}, not proposed",
                current.status.as_str()
            )));
        }
        let status = if approve {
            ProposalStatus::Approved
        } else {
            ProposalStatus::Rejected
        };
        let now = now_rfc3339();
        tx.execute(
            "UPDATE consolidation_proposals SET status = ?1, reviewed_at = ?2, reviewed_by = ?3 \
             WHERE id = ?4",
            params![status.as_str(), now, actor, id],
        )?;
        audit(
            &tx,
            actor,
            "consolidation.review",
            "consolidation",
            Some(id),
            serde_json::json!({ "status": status.as_str() }),
        )?;
        tx.commit()?;
        self.get_consolidation_proposal(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id} after review")))
    }

    /// Recorded apply/revert steps for a proposal, oldest first.
    pub fn consolidation_history(
        &self,
        proposal_id: &str,
    ) -> Result<Vec<ConsolidationHistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, proposal_id, action, before_json, after_json, actor, created_at \
             FROM consolidation_history WHERE proposal_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([proposal_id], |row| {
            let before_json: String = row.get(3)?;
            let after_json: String = row.get(4)?;
            Ok(ConsolidationHistoryEntry {
                id: row.get(0)?,
                proposal_id: row.get(1)?,
                action: row.get(2)?,
                before: serde_json::from_str(&before_json).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                after: serde_json::from_str(&after_json).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                actor: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }
}

/// Input for a consolidation proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewConsolidationProposal {
    pub kind: ConsolidationKind,
    pub target_kind: KnowledgeSubjectKind,
    pub target_id: String,
    pub member_ids: Vec<String>,
    pub rationale: Option<String>,
    pub preview: Value,
    pub requested_by: String,
}

const PROPOSAL_COLUMNS: &str = "id, kind, target_kind, target_id, member_ids_json, rationale, \
     preview_json, status, requested_by, created_at, reviewed_at, reviewed_by, applied_at, \
     reverted_at";

fn proposal_from_row(row: &Row<'_>) -> rusqlite::Result<ConsolidationProposal> {
    let kind: String = row.get(1)?;
    let target_kind: String = row.get(2)?;
    let members_json: String = row.get(4)?;
    let preview_json: String = row.get(6)?;
    let status: String = row.get(7)?;
    Ok(ConsolidationProposal {
        id: row.get(0)?,
        kind: ConsolidationKind::from_str(&kind).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        target_kind: KnowledgeSubjectKind::from_str(&target_kind).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        target_id: row.get(3)?,
        member_ids: serde_json::from_str(&members_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        rationale: row.get(5)?,
        preview: serde_json::from_str(&preview_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status: ProposalStatus::from_str(&status).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        requested_by: row.get(8)?,
        created_at: row.get(9)?,
        reviewed_at: row.get(10)?,
        reviewed_by: row.get(11)?,
        applied_at: row.get(12)?,
        reverted_at: row.get(13)?,
    })
}

pub(crate) fn read_proposal(conn: &Connection, id: &str) -> Result<Option<ConsolidationProposal>> {
    let sql = format!("SELECT {PROPOSAL_COLUMNS} FROM consolidation_proposals WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.query_row([id], proposal_from_row).optional()?)
}

/// Move a proposal to `applied` and stamp its apply time.
pub(crate) fn mark_proposal_applied(conn: &Connection, id: &str, at: &str) -> Result<()> {
    let changed = conn.execute(
        "UPDATE consolidation_proposals SET status = 'applied', applied_at = ?1 WHERE id = ?2 \
         AND status = 'approved'",
        params![at, id],
    )?;
    if changed == 0 {
        return Err(KhemnoraError::Conflict(format!(
            "proposal {id} is not approved"
        )));
    }
    Ok(())
}

/// Move a proposal to `reverted` and stamp its reversal time.
pub(crate) fn mark_proposal_reverted(conn: &Connection, id: &str, at: &str) -> Result<()> {
    let changed = conn.execute(
        "UPDATE consolidation_proposals SET status = 'reverted', reverted_at = ?1 WHERE id = ?2 \
         AND status = 'applied'",
        params![at, id],
    )?;
    if changed == 0 {
        return Err(KhemnoraError::Conflict(format!(
            "proposal {id} is not applied"
        )));
    }
    Ok(())
}

/// Append one apply/revert step inside an existing transaction.
pub(crate) fn append_history_in_tx(
    conn: &Connection,
    proposal_id: &str,
    action: &str,
    before: &Value,
    after: &Value,
    actor: &str,
    at: &str,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO consolidation_history (proposal_id, action, before_json, after_json, \
         actor, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            proposal_id,
            action,
            serde_json::to_string(before)?,
            serde_json::to_string(after)?,
            actor,
            at
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Insert or refresh one relation inside an existing transaction.
pub(crate) fn record_relation_in_tx(
    conn: &Connection,
    new: &NewKnowledgeRelation,
) -> Result<KnowledgeRelation> {
    let (left_kind, left_id, right_kind, right_id) = if new.relation.is_symmetric() {
        canonical_pair(
            new.left_kind.as_str(),
            &new.left_id,
            new.right_kind.as_str(),
            &new.right_id,
        )
    } else {
        (
            new.left_kind.as_str(),
            new.left_id.as_str(),
            new.right_kind.as_str(),
            new.right_id.as_str(),
        )
    };
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, status FROM knowledge_relations \
             WHERE left_kind = ?1 AND left_id = ?2 AND right_kind = ?3 AND right_id = ?4 \
               AND relation = ?5",
            params![
                left_kind,
                left_id,
                right_kind,
                right_id,
                new.relation.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, status)) = existing {
        if status == RelationStatus::Candidate.as_str() {
            conn.execute(
                "UPDATE knowledge_relations SET score = ?1, reasons_json = ?2 WHERE id = ?3",
                params![new.score, serde_json::to_string(&new.reasons)?, id],
            )?;
        }
        return read_relation(conn, &id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("relation {id}")));
    }

    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO knowledge_relations (id, left_kind, left_id, right_kind, right_id, \
         relation, score, reasons_json, status, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'candidate', ?9)",
        params![
            id,
            left_kind,
            left_id,
            right_kind,
            right_id,
            new.relation.as_str(),
            new.score,
            serde_json::to_string(&new.reasons)?,
            now
        ],
    )?;
    read_relation(conn, &id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("relation {id} after insert")))
}

pub(crate) fn read_relation(conn: &Connection, id: &str) -> Result<Option<KnowledgeRelation>> {
    let sql = format!("SELECT {RELATION_COLUMNS} FROM knowledge_relations WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.query_row([id], relation_from_row).optional()?)
}

pub(crate) fn validate_subject_exists(
    conn: &Connection,
    kind: KnowledgeSubjectKind,
    id: &str,
) -> Result<()> {
    let exists: bool = match kind {
        KnowledgeSubjectKind::Memory => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memories WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?,
        KnowledgeSubjectKind::Claim => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM claims WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?,
        KnowledgeSubjectKind::Entity => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM entities WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?,
    };
    if exists {
        Ok(())
    } else {
        Err(KhemnoraError::NotFound(format!("{} {id}", kind.as_str())))
    }
}

/// Distinct normalized terms of a text, used for candidate generation.
pub(crate) fn normalized_terms(text: &str) -> BTreeSet<String> {
    fold_for_match(text)
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|term| !term.is_empty())
        .map(str::to_string)
        .collect()
}

/// Jaccard similarity of two sets.
pub(crate) fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    intersection / union
}

/// Round to four decimals for stable reports.
pub(crate) fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_is_unicode_aware_and_preserves_scripts() {
        assert_eq!(fold_for_match("  ＣＡＦÉ   Crème "), "café crème");
        assert_eq!(fold_for_match("กรุงเทพ"), "กรุงเทพ");
        assert_eq!(fold_for_match("МОСКВА"), "москва");
        assert_eq!(fold_for_match("日本語"), "日本語");
        // Diacritics are preserved: they distinguish different words.
        assert_ne!(fold_for_match("cafe"), fold_for_match("café"));
    }

    #[test]
    fn entity_names_ignore_edge_punctuation_not_inner_meaning() {
        assert_eq!(normalize_entity_name("  Acme, Inc. "), "acme inc");
        assert_eq!(normalize_entity_name("ACME  Inc"), "acme inc");
        assert_eq!(normalize_entity_name("บริษัท จำกัด"), "บริษัท จำกัด");
        assert_ne!(
            normalize_entity_name("Acme"),
            normalize_entity_name("Acme Corp")
        );
    }

    #[test]
    fn predicates_normalize_to_snake_case() {
        assert_eq!(normalize_predicate("  Employee Count "), "employee_count");
        assert_eq!(normalize_predicate("has-employees"), "has_employees");
        assert_eq!(normalize_predicate("จำนวนพนักงาน"), "จำนวนพนักงาน");
    }

    #[test]
    fn content_key_ignores_valid_time_and_number_format() {
        let scope = serde_json::json!({"region": "TH"});
        let a = claim_content_key("Acme", "Employees", 1, "120", Some("people"), &scope);
        let b = claim_content_key("acme", "employees", 1, "120.0", Some(" People "), &scope);
        assert_eq!(a, b);
        let c = claim_content_key("Acme", "employees", 1, "120", Some("people"), &scope);
        assert_eq!(a, c);
        let different_unit =
            claim_content_key("Acme", "employees", 1, "120", Some("(percent)"), &scope);
        assert_ne!(a, different_unit);
        let different_scope = claim_content_key(
            "Acme",
            "employees",
            1,
            "120",
            Some("people"),
            &serde_json::json!({"region": "US"}),
        );
        assert_ne!(a, different_scope);
    }

    #[test]
    fn intervals_never_invent_overlap() {
        let bounded = TimeInterval::new(
            Some("2024-01-01T00:00:00Z".into()),
            Some("2024-06-01T00:00:00Z".into()),
        )
        .unwrap();
        let later = TimeInterval::new(
            Some("2024-06-01T00:00:00Z".into()),
            Some("2025-01-01T00:00:00Z".into()),
        )
        .unwrap();
        assert_eq!(bounded.overlaps(&later).unwrap(), Some(false));
        assert_eq!(
            bounded.relation_to(&later).unwrap(),
            TemporalRelation::Before
        );

        let unknown = TimeInterval::unbounded();
        assert_eq!(unknown.overlaps(&bounded).unwrap(), None);
        assert_eq!(
            unknown.relation_to(&bounded).unwrap(),
            TemporalRelation::Uncertain
        );
        // Two missing timestamps are not evidence of equality: classifying
        // them as Equal turned unknown dates into a contradiction.
        assert_eq!(
            unknown.relation_to(&TimeInterval::unbounded()).unwrap(),
            TemporalRelation::Uncertain
        );
        assert_eq!(unknown.contains("2024-03-01T00:00:00Z").unwrap(), None);
        assert_eq!(
            bounded.contains("2023-01-01T00:00:00Z").unwrap(),
            Some(false)
        );
        assert_eq!(
            bounded.contains("2024-03-01T00:00:00Z").unwrap(),
            Some(true)
        );
    }

    #[test]
    fn partially_known_interval_is_reported() {
        let interval = TimeInterval::from_only("2024-01-01T00:00:00Z").unwrap();
        assert!(interval.is_partially_known());
        assert!(!interval.is_fully_unknown());
        assert_eq!(
            interval.relation_to(&TimeInterval::unbounded()).unwrap(),
            TemporalRelation::Uncertain
        );
    }

    #[test]
    fn confidence_stays_unknown_without_evidence() {
        let result = evaluate_claim_confidence(&ClaimConfidenceInputs::default());
        assert_eq!(result.value, None);
        assert!(result
            .unknowns
            .iter()
            .any(|u| u.contains("base confidence")));
    }

    #[test]
    fn confidence_explains_known_evidence() {
        let inputs = ClaimConfidenceInputs {
            base_confidence: Some(0.8),
            reliabilities: vec![EvidenceReliability {
                reliability: Some(0.9),
                basis: "document:reviewed".into(),
            }],
            corroborating_sources: 2,
            contradicting_sources: 0,
            independently_verified: false,
        };
        let result = evaluate_claim_confidence(&inputs);
        let value = result.value.unwrap();
        assert!((0.8..=0.98).contains(&value), "{value}");
        assert!(result.reasons.iter().any(|r| r.contains("corroborating")));
    }

    #[test]
    fn confidence_caps_when_reliability_is_unknown() {
        let inputs = ClaimConfidenceInputs {
            base_confidence: Some(0.95),
            reliabilities: vec![EvidenceReliability {
                reliability: None,
                basis: "unknown".into(),
            }],
            corroborating_sources: 3,
            contradicting_sources: 0,
            independently_verified: true,
        };
        let result = evaluate_claim_confidence(&inputs);
        assert!(result.value.unwrap() <= 0.75);
        assert!(result.unknowns.iter().any(|u| u.contains("unknown")));
    }

    #[test]
    fn parse_instant_accepts_rfc3339_offsets_and_dates() {
        let utc = parse_instant("2026-12-23T03:00:00Z").unwrap();
        let offset = parse_instant("2026-12-23T10:00:00+07:00").unwrap();
        assert_eq!(utc, offset);
        let midnight = parse_instant("2026-12-23").unwrap();
        assert_eq!(midnight, parse_instant("2026-12-23T00:00:00Z").unwrap());
        // Existing vault rows may carry sub-millisecond precision.
        let precise = parse_instant("2026-12-23T03:00:00.123456789Z").unwrap();
        assert_eq!(
            crate::format_rfc3339_millis(precise),
            "2026-12-23T03:00:00.123Z"
        );
        assert!(parse_instant("not a timestamp").is_err());
        assert!(parse_instant("2026-13-40").is_err());
    }

    #[test]
    fn formatting_keeps_the_persisted_millisecond_utc_shape() {
        let parsed = parse_instant("2026-12-23T03:00:00.123456Z").unwrap();
        assert_eq!(
            crate::format_rfc3339_millis(parsed),
            "2026-12-23T03:00:00.123Z"
        );
        let shifted = crate::shift_rfc3339(
            "2026-12-23T03:00:00.123Z",
            jiff::SignedDuration::from_hours(-1),
        )
        .unwrap();
        assert_eq!(shifted, "2026-12-23T02:00:00.123Z");
    }
}
