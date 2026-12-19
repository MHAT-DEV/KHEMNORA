//! Compact task handoff packages: a structured brief that lets another agent
//! resume work without replaying the whole conversation.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::models::{Memory, MemoryKind};
use crate::now_rfc3339;
use crate::retrieval::{RetrievalHit, RetrievalQuery};
use crate::tokens::Tokenizer;

/// Cue anchors or tags that mark a memory as describing the goal.
const GOAL_CUES: &[&str] = &["goal", "objective"];
/// Cue anchors or tags that mark a memory as describing a constraint.
const CONSTRAINT_CUES: &[&str] = &["constraint", "limit", "rule"];
/// Cue anchors or tags that mark a memory as recording a decision.
const DECISION_CUES: &[&str] = &["decision", "decided"];
/// Cue anchors or tags that mark a memory as raising a question or blocker.
const QUESTION_CUES: &[&str] = &["question", "open", "blocker"];
/// Cue anchors or tags that mark a memory as describing a next action.
const NEXT_CUES: &[&str] = &["next", "todo", "action"];

/// Section slots tracked by the budget writer.
const SECTION_CONSTRAINTS: usize = 0;
const SECTION_DECISIONS: usize = 1;
const SECTION_QUESTIONS: usize = 2;
const SECTION_NEXT_STEPS: usize = 3;
const SECTION_EVIDENCE: usize = 4;

/// A handoff build request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffRequest {
    pub task: String,
    pub query: RetrievalQuery,
    pub token_budget: usize,
    pub max_items: usize,
}

impl Default for HandoffRequest {
    fn default() -> Self {
        Self {
            task: String::new(),
            query: RetrievalQuery::default(),
            token_budget: 1_200,
            max_items: 20,
        }
    }
}

impl HandoffRequest {
    pub fn new(task: impl Into<String>) -> Self {
        let task = task.into();
        Self {
            query: RetrievalQuery::for_text(task.clone()),
            task,
            ..Self::default()
        }
    }

    pub fn with_budget(mut self, token_budget: usize) -> Self {
        self.token_budget = token_budget;
        self
    }
}

/// One memory carried into the handoff evidence list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffEvidence {
    pub memory_id: String,
    pub kind: MemoryKind,
    pub content: String,
    pub score: f64,
    pub source_document_id: Option<String>,
}

/// Structured, budgeted continuation brief.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffPackage {
    pub task: String,
    pub created_at: String,
    pub goal: Option<String>,
    pub constraints: Vec<String>,
    pub decisions: Vec<String>,
    pub open_questions: Vec<String>,
    pub next_steps: Vec<String>,
    pub evidence: Vec<HandoffEvidence>,
    pub token_budget: usize,
    pub tokens_used: usize,
    /// Evidence items that did not fit the budget.
    pub omitted_items: usize,
}

impl HandoffPackage {
    /// Deterministic Markdown rendering.
    ///
    /// Sections appear only when non-empty and no timestamp is included, so
    /// two packages with the same content render identically.
    pub fn render(&self) -> String {
        let mut out = format!("Task: {}", self.task);
        if let Some(goal) = &self.goal {
            out.push_str("\n\nGoal: ");
            out.push_str(goal);
        }
        let sections = [
            ("Constraints", &self.constraints),
            ("Decisions", &self.decisions),
            ("Open questions", &self.open_questions),
            ("Next steps", &self.next_steps),
        ];
        for (heading, items) in sections {
            if items.is_empty() {
                continue;
            }
            out.push_str("\n\n");
            out.push_str(heading);
            out.push(':');
            for item in items {
                out.push_str("\n- ");
                out.push_str(item);
            }
        }
        if !self.evidence.is_empty() {
            out.push_str("\n\nEvidence:");
            for evidence in &self.evidence {
                out.push_str("\n- ");
                out.push_str(&evidence_line(evidence));
            }
        }
        out
    }
}

/// One rendered evidence line. The memory id leads so truncation keeps it.
fn evidence_line(evidence: &HandoffEvidence) -> String {
    format!(
        "{} [{}] {}",
        evidence.memory_id, evidence.kind, evidence.content
    )
}

/// Normalized content key used to deduplicate list entries.
fn normalize_content(content: &str) -> String {
    content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// True when any cue anchor or tag mentions one of `cues`.
fn mentions(memory: &Memory, cues: &[&str]) -> bool {
    memory
        .cue_anchors
        .iter()
        .chain(memory.tags.iter())
        .any(|text| {
            let text = text.to_lowercase();
            cues.iter().any(|cue| text.contains(cue))
        })
}

/// Append `content` unless an equivalent normalized entry already exists.
fn push_unique(items: &mut Vec<String>, seen: &mut HashSet<String>, content: &str) {
    if seen.insert(normalize_content(content)) {
        items.push(content.to_string());
    }
}

/// Collect every hit whose cue anchors or tags mention `cues`, deduplicated.
fn collect_mentions(hits: &[RetrievalHit], cues: &[&str]) -> Vec<String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for hit in hits {
        if mentions(&hit.memory, cues) {
            push_unique(&mut items, &mut seen, &hit.memory.content);
        }
    }
    items
}

/// Collect memories of `kinds`, skipping the memory used as the goal.
fn collect_kinds(
    hits: &[RetrievalHit],
    kinds: &[MemoryKind],
    goal_id: Option<&str>,
) -> Vec<String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for hit in hits {
        if Some(hit.memory.id.as_str()) == goal_id {
            continue;
        }
        if kinds.contains(&hit.memory.kind) {
            push_unique(&mut items, &mut seen, &hit.memory.content);
        }
    }
    items
}

/// Budget-aware writer that mirrors [`HandoffPackage::render`] exactly.
struct PackageBuilder<'a> {
    tokenizer: &'a dyn Tokenizer,
    budget: usize,
    text: String,
    used: usize,
    goal: Option<String>,
    constraints: Vec<String>,
    decisions: Vec<String>,
    open_questions: Vec<String>,
    next_steps: Vec<String>,
    evidence: Vec<HandoffEvidence>,
    omitted_items: usize,
    started: [bool; 5],
}

impl<'a> PackageBuilder<'a> {
    fn new(tokenizer: &'a dyn Tokenizer, budget: usize, header: String) -> Self {
        let used = tokenizer.count(&header);
        Self {
            tokenizer,
            budget,
            text: header,
            used,
            goal: None,
            constraints: Vec::new(),
            decisions: Vec::new(),
            open_questions: Vec::new(),
            next_steps: Vec::new(),
            evidence: Vec::new(),
            omitted_items: 0,
            started: [false; 5],
        }
    }

    /// Fit `item` after `prefix` into the remaining budget.
    ///
    /// Returns the possibly truncated text actually written.
    fn fit(&mut self, prefix: &str, item: &str) -> Option<String> {
        let remaining = self.budget.saturating_sub(self.used);
        if remaining == 0 {
            return None;
        }
        let prefix_tokens = self.tokenizer.count(prefix);
        if prefix_tokens >= remaining {
            return None;
        }
        let room = remaining - prefix_tokens;
        let mut piece = if self.tokenizer.count(item) <= room {
            item.to_string()
        } else {
            self.tokenizer.truncate(item, room)
        };
        loop {
            if piece.trim().is_empty() {
                return None;
            }
            let candidate = format!("{}{}{}", self.text, prefix, piece);
            if self.tokenizer.count(&candidate) <= self.budget {
                self.text = candidate;
                self.used = self.tokenizer.count(&self.text);
                return Some(piece);
            }
            piece.pop();
        }
    }

    fn add_goal(&mut self, content: &str) {
        if let Some(piece) = self.fit("\n\nGoal: ", content) {
            self.goal = Some(piece);
        }
    }

    fn add_section(&mut self, section: usize, heading: &str, item: &str) {
        let prefix = if self.started[section] {
            "\n- ".to_string()
        } else {
            format!("\n\n{heading}:\n- ")
        };
        if let Some(piece) = self.fit(&prefix, item) {
            self.started[section] = true;
            match section {
                SECTION_CONSTRAINTS => self.constraints.push(piece),
                SECTION_DECISIONS => self.decisions.push(piece),
                SECTION_QUESTIONS => self.open_questions.push(piece),
                SECTION_NEXT_STEPS => self.next_steps.push(piece),
                _ => {}
            }
        }
    }

    fn add_evidence(&mut self, evidence: HandoffEvidence) {
        let section_prefix = if self.started[SECTION_EVIDENCE] {
            "\n- ".to_string()
        } else {
            "\n\nEvidence:\n- ".to_string()
        };
        let prefix = format!(
            "{}{} [{}] ",
            section_prefix, evidence.memory_id, evidence.kind
        );
        match self.fit(&prefix, &evidence.content) {
            Some(piece) => {
                self.started[SECTION_EVIDENCE] = true;
                let mut kept = evidence;
                kept.content = piece;
                self.evidence.push(kept);
            }
            None => self.omitted_items += 1,
        }
    }

    fn finish(self, task: String, token_budget: usize) -> HandoffPackage {
        HandoffPackage {
            task,
            created_at: now_rfc3339(),
            goal: self.goal,
            constraints: self.constraints,
            decisions: self.decisions,
            open_questions: self.open_questions,
            next_steps: self.next_steps,
            evidence: self.evidence,
            token_budget,
            tokens_used: self.used,
            omitted_items: self.omitted_items,
        }
    }
}

impl Store {
    /// Build a handoff package from the most relevant memories.
    ///
    /// Memories are bucketed by cue anchors, tags and kind into goal,
    /// constraints, decisions, open questions and next steps; the rest become
    /// evidence. Everything is compressed to fit `request.token_budget`.
    ///
    /// A `token_budget` of zero yields an empty package without error. A
    /// non-zero budget too small for the `Task:` header is `Invalid`.
    pub fn build_handoff(
        &self,
        request: &HandoffRequest,
        tokenizer: &dyn Tokenizer,
        embedder: &dyn Embedder,
    ) -> Result<HandoffPackage> {
        let task = request.task.trim();
        if task.is_empty() {
            return Err(KhemnoraError::Invalid(
                "handoff task cannot be empty".to_string(),
            ));
        }
        let header = format!("Task: {task}");
        if request.token_budget == 0 {
            return Ok(HandoffPackage {
                task: task.to_string(),
                created_at: now_rfc3339(),
                goal: None,
                constraints: Vec::new(),
                decisions: Vec::new(),
                open_questions: Vec::new(),
                next_steps: Vec::new(),
                evidence: Vec::new(),
                token_budget: 0,
                tokens_used: 0,
                omitted_items: 0,
            });
        }
        if tokenizer.count(&header) > request.token_budget {
            return Err(KhemnoraError::Invalid(format!(
                "handoff task header needs {} tokens but the budget is {}",
                tokenizer.count(&header),
                request.token_budget
            )));
        }

        let mut query = request.query.clone();
        query.limit = request.max_items.max(10);
        query.candidate_pool = query.candidate_pool.max(200);
        query.include_sources = false;
        query.rerank = true;
        let result = self.hybrid_search(&query, embedder)?;
        let hits = &result.hits;

        // Goal: first cue match, else the first Strategic or Project memory.
        let mut goal_content: Option<String> = None;
        let mut goal_id: Option<String> = None;
        for hit in hits {
            if mentions(&hit.memory, GOAL_CUES) {
                goal_content = Some(hit.memory.content.clone());
                goal_id = Some(hit.memory.id.clone());
                break;
            }
        }
        if goal_content.is_none() {
            for hit in hits {
                if matches!(hit.memory.kind, MemoryKind::Strategic | MemoryKind::Project) {
                    goal_content = Some(hit.memory.content.clone());
                    goal_id = Some(hit.memory.id.clone());
                    break;
                }
            }
        }
        let goal_id = goal_id.as_deref();

        // Structured buckets: cue matches first, then kind fallbacks.
        let mut constraints = collect_mentions(hits, CONSTRAINT_CUES);
        if constraints.is_empty() {
            constraints = collect_kinds(hits, &[MemoryKind::Strategic], goal_id);
        }
        let mut decisions = collect_mentions(hits, DECISION_CUES);
        if decisions.is_empty() {
            decisions = collect_kinds(hits, &[MemoryKind::Project], goal_id);
        }
        let mut open_questions = collect_mentions(hits, QUESTION_CUES);
        if open_questions.is_empty() {
            open_questions = collect_kinds(hits, &[MemoryKind::Working], goal_id);
        }
        let mut next_steps = collect_mentions(hits, NEXT_CUES);
        if next_steps.is_empty() {
            next_steps = collect_kinds(hits, &[MemoryKind::Procedural], goal_id);
        }

        // Evidence: everything retrieved, capped by max_items.
        let mut evidence = Vec::new();
        for hit in hits.iter().take(request.max_items) {
            let source_document_id = self
                .memory_sources(&hit.memory.id)?
                .into_iter()
                .find_map(|source| source.document_id);
            evidence.push(HandoffEvidence {
                memory_id: hit.memory.id.clone(),
                kind: hit.memory.kind,
                content: hit.memory.content.clone(),
                score: hit.score,
                source_document_id,
            });
        }

        // Budget: header, then structured lists, then evidence.
        let mut builder = PackageBuilder::new(tokenizer, request.token_budget, header);
        if let Some(goal) = &goal_content {
            builder.add_goal(goal);
        }
        for item in &constraints {
            builder.add_section(SECTION_CONSTRAINTS, "Constraints", item);
        }
        for item in &decisions {
            builder.add_section(SECTION_DECISIONS, "Decisions", item);
        }
        for item in &open_questions {
            builder.add_section(SECTION_QUESTIONS, "Open questions", item);
        }
        for item in &next_steps {
            builder.add_section(SECTION_NEXT_STEPS, "Next steps", item);
        }
        for evidence in evidence {
            builder.add_evidence(evidence);
        }

        Ok(builder.finish(task.to_string(), request.token_budget))
    }
}
