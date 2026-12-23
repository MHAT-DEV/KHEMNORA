//! Representative Thai/English retrieval benchmark over the existing hybrid
//! search. The corpus is declarative and the harness uses a disposable
//! in-memory vault, so it can run from the CLI, a test or an agent without
//! touching the user's knowledge.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::models::{MemoryKind, NewMemory};
use crate::retrieval::{RetrievalHit, RetrievalQuery, SearchMode};

/// One benchmark document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkDocument {
    pub key: String,
    pub content: String,
}

/// One query with its relevant document keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkCase {
    pub text: String,
    pub relevant: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Optional hand-written category (paraphrase, ambiguous, entity, …) used
    /// for miss analysis. Not a model output.
    #[serde(default)]
    pub category: Option<String>,
}

/// Declarative benchmark input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmark {
    pub name: String,
    pub documents: Vec<RetrievalBenchmarkDocument>,
    pub cases: Vec<RetrievalBenchmarkCase>,
}

impl RetrievalBenchmark {
    pub fn from_json(value: &serde_json::Value) -> Result<Self> {
        Ok(serde_json::from_value(value.clone())?)
    }

    pub fn validate(&self) -> Result<()> {
        if self.documents.is_empty() || self.cases.is_empty() {
            return Err(KhemnoraError::Invalid(
                "benchmark needs at least one document and one case".to_string(),
            ));
        }
        let keys: BTreeSet<&str> = self
            .documents
            .iter()
            .map(|document| document.key.as_str())
            .collect();
        if keys.len() != self.documents.len() {
            return Err(KhemnoraError::Invalid(
                "benchmark document keys must be unique".to_string(),
            ));
        }
        for case in &self.cases {
            if case.relevant.is_empty() {
                return Err(KhemnoraError::Invalid(format!(
                    "benchmark case `{}` has no relevant keys",
                    case.text
                )));
            }
            for key in &case.relevant {
                if !keys.contains(key.as_str()) {
                    return Err(KhemnoraError::Invalid(format!(
                        "benchmark case `{}` references unknown key `{key}`",
                        case.text
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Why a labelled relevant memory was not found in the top ten.
///
/// These are computed from the query, the labelled documents and the ranks;
/// they are a starting point for inspection, not a root-cause proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissReason {
    /// The memory was returned, but below the measured cut-off.
    RankedBelowCutoff,
    /// Query and relevant document use different scripts (Thai vs Latin).
    CrossLanguage,
    /// Several memories are relevant and only some were found.
    PartialAmbiguity,
    /// Same script, but no shared searchable term.
    LexicalGap,
}

impl MissReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            MissReason::RankedBelowCutoff => "ranked_below_cutoff",
            MissReason::CrossLanguage => "cross_language",
            MissReason::PartialAmbiguity => "partial_ambiguity",
            MissReason::LexicalGap => "lexical_gap",
        }
    }
}

/// One observed miss, kept so an average can be checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkMiss {
    pub text: String,
    pub relevant_ranks: BTreeMap<String, Option<usize>>,
    pub top_keys: Vec<String>,
    /// Computed classification for the miss.
    #[serde(default = "unknown_miss_reason")]
    pub reason: MissReason,
    /// Hand-written case category, when the corpus has one.
    #[serde(default)]
    pub category: Option<String>,
}

fn unknown_miss_reason() -> MissReason {
    MissReason::LexicalGap
}

/// Aggregate metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkMetrics {
    pub queries: usize,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
    /// Precision in the top five.
    pub context_relevance: f64,
    /// Share of the top five that are relevant.
    #[serde(default)]
    pub precision_at_5: f64,
    /// Normalized discounted gain over the top ten.
    #[serde(default)]
    pub ndcg_at_10: f64,
    pub duplicate_retrieval_rate: f64,
    pub mean_latency_ms: f64,
    pub misses: Vec<RetrievalBenchmarkMiss>,
}

/// Which embedder produced a benchmark, so runs cannot be compared silently
/// across models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchmarkEmbedding {
    pub model_id: String,
    pub dimensions: usize,
    /// False for the lexical hashing embedder: its vectors are not evidence of
    /// multilingual semantic quality.
    pub semantic: bool,
}

/// Metrics for the whole benchmark and for each labelled language.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkReport {
    pub benchmark: String,
    pub mode: String,
    #[serde(default)]
    pub options: RetrievalBenchmarkOptions,
    #[serde(default)]
    pub embedding: Option<BenchmarkEmbedding>,
    /// Time to index the whole corpus once, in milliseconds.
    #[serde(default)]
    pub indexing_latency_ms: f64,
    /// Bytes of vectors stored for the benchmark embedder.
    #[serde(default)]
    pub embedding_storage_bytes: usize,
    pub overall: RetrievalBenchmarkMetrics,
    /// Grouped by the case's `language` label. Cross-language labels use
    /// `source->target`, for example `th->en`.
    pub by_language: BTreeMap<String, RetrievalBenchmarkMetrics>,
}

/// Search behaviour under test. Defaults match a plain interactive search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievalBenchmarkOptions {
    pub limit: usize,
    /// Remove repeated content from the result page.
    pub deduplicate: bool,
    /// Apply maximal marginal relevance to the result page.
    pub diversify: bool,
}

/// One measured metric that fell below a recorded baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkRegression {
    /// `overall` or the language group label, for example `th->en`.
    pub group: String,
    pub metric: String,
    pub baseline: f64,
    /// `None` when the group is missing from the current report.
    pub current: Option<f64>,
}

/// Result of comparing a run with a baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkComparison {
    /// Every regression, per group, never collapsed into one score.
    pub regressions: Vec<BenchmarkRegression>,
    /// Set when mode, options or embedder differ: the numbers are then not
    /// comparable and no regression claim should be made.
    pub incomparable: Option<String>,
}

impl BenchmarkComparison {
    pub fn is_clean(&self) -> bool {
        self.incomparable.is_none() && self.regressions.is_empty()
    }
}

impl Default for RetrievalBenchmarkOptions {
    fn default() -> Self {
        Self {
            limit: 10,
            deduplicate: false,
            diversify: false,
        }
    }
}

/// Spread of one metric across repeated identical runs.
///
/// Neural embedding scores are not bit-reproducible, so a single run is not a
/// model comparison. `min`/`mean`/`max` make the noise visible instead of
/// promoting a model from one favorable run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricSpread {
    pub min: f64,
    pub mean: f64,
    pub max: f64,
}

impl MetricSpread {
    fn from(values: &[f64]) -> Self {
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        Self { min, mean, max }
    }

    /// Distance between the best and worst run.
    pub fn spread(&self) -> f64 {
        self.max - self.min
    }
}

/// Run-to-run variance for the headline retrieval metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkVariance {
    pub runs: usize,
    pub overall_recall_at_10: MetricSpread,
    pub overall_mrr: MetricSpread,
    pub overall_ndcg_at_10: MetricSpread,
    pub overall_duplicate_retrieval_rate: MetricSpread,
    /// Recall@10 per language group, for groups present in every run.
    pub by_language_recall_at_10: BTreeMap<String, MetricSpread>,
}

impl BenchmarkVariance {
    /// True when every run produced exactly the same headline metrics.
    pub fn is_stable(&self) -> bool {
        self.overall_recall_at_10.spread() == 0.0
            && self.overall_mrr.spread() == 0.0
            && self.overall_ndcg_at_10.spread() == 0.0
            && self.overall_duplicate_retrieval_rate.spread() == 0.0
            && self
                .by_language_recall_at_10
                .values()
                .all(|spread| spread.spread() == 0.0)
    }
}

/// Summarize repeated runs of the same benchmark, mode, options and embedder.
///
/// Mixing runs from different configurations is rejected: their spread would
/// be configuration difference, not noise.
pub fn benchmark_variance(reports: &[RetrievalBenchmarkReport]) -> Result<BenchmarkVariance> {
    let first = reports.first().ok_or_else(|| {
        KhemnoraError::Invalid("at least one benchmark report is required".to_string())
    })?;
    if reports.iter().any(|report| {
        report.mode != first.mode
            || report.options != first.options
            || report.embedding != first.embedding
    }) {
        return Err(KhemnoraError::Invalid(
            "repeated benchmark runs must use the same mode, options and embedder".to_string(),
        ));
    }
    let values = |metric: fn(&RetrievalBenchmarkMetrics) -> f64| -> Vec<f64> {
        reports
            .iter()
            .map(|report| metric(&report.overall))
            .collect()
    };
    let mut by_language_recall_at_10 = BTreeMap::new();
    for group in first.by_language.keys() {
        let group_values: Option<Vec<f64>> = reports
            .iter()
            .map(|report| {
                report
                    .by_language
                    .get(group)
                    .map(|metrics| metrics.recall_at_10)
            })
            .collect();
        if let Some(group_values) = group_values {
            by_language_recall_at_10.insert(group.clone(), MetricSpread::from(&group_values));
        }
    }
    Ok(BenchmarkVariance {
        runs: reports.len(),
        overall_recall_at_10: MetricSpread::from(&values(|metrics| metrics.recall_at_10)),
        overall_mrr: MetricSpread::from(&values(|metrics| metrics.mrr)),
        overall_ndcg_at_10: MetricSpread::from(&values(|metrics| metrics.ndcg_at_10)),
        overall_duplicate_retrieval_rate: MetricSpread::from(&values(|metrics| {
            metrics.duplicate_retrieval_rate
        })),
        by_language_recall_at_10,
    })
}

fn normalized(hit: &RetrievalHit) -> String {
    hit.memory
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn rank(hits: &[RetrievalHit], ids: &BTreeMap<String, String>, key: &str) -> Option<usize> {
    let id = ids.get(key)?;
    hits.iter()
        .position(|hit| &hit.memory.id == id)
        .map(|index| index + 1)
}

fn key_of<'a>(ids: &'a BTreeMap<String, String>, hit: &RetrievalHit) -> Option<&'a str> {
    ids.iter()
        .find(|(_, id)| **id == hit.memory.id)
        .map(|(key, _)| key.as_str())
}

fn has_thai(text: &str) -> bool {
    text.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c))
}

/// Classify one miss from ranks, scripts and the number of relevant documents.
fn classify_miss(
    case: &RetrievalBenchmarkCase,
    benchmark: &RetrievalBenchmark,
    ranks: &[usize],
) -> MissReason {
    if !ranks.is_empty() && ranks.iter().all(|rank| *rank > 10) {
        return MissReason::RankedBelowCutoff;
    }
    let query_thai = has_thai(&case.text);
    let script_mismatch = benchmark
        .documents
        .iter()
        .filter(|document| case.relevant.iter().any(|key| key == &document.key))
        .any(|document| has_thai(&document.content) != query_thai);
    if script_mismatch {
        return MissReason::CrossLanguage;
    }
    if case.relevant.len() > 1 && !ranks.is_empty() {
        return MissReason::PartialAmbiguity;
    }
    MissReason::LexicalGap
}

fn measure(
    store: &Store,
    benchmark: &RetrievalBenchmark,
    ids: &BTreeMap<String, String>,
    mode: SearchMode,
    language: Option<&str>,
    embedder: &dyn Embedder,
    options: &RetrievalBenchmarkOptions,
) -> Result<RetrievalBenchmarkMetrics> {
    let mut queries = 0usize;
    let mut recall5 = 0.0;
    let mut recall10 = 0.0;
    let mut mrr = 0.0;
    let mut context = 0.0;
    let mut precision5 = 0.0;
    let mut ndcg10 = 0.0;
    let mut duplicates = 0.0;
    let mut latency = 0.0;
    let mut misses = Vec::new();
    for case in &benchmark.cases {
        if language.is_some_and(|wanted| case.language.as_deref() != Some(wanted)) {
            continue;
        }
        let mut query = RetrievalQuery::for_text(case.text.clone());
        query.mode = mode;
        query.limit = options.limit;
        query.deduplicate = options.deduplicate;
        query.diversify = options.diversify;
        let started = Instant::now();
        let result = store.hybrid_search(&query, embedder)?;
        latency += started.elapsed().as_secs_f64() * 1_000.0;
        let hits = result.hits;
        let relevant: BTreeSet<&str> = case.relevant.iter().map(String::as_str).collect();
        let ranks: Vec<usize> = relevant
            .iter()
            .filter_map(|key| rank(&hits, ids, key))
            .collect();
        let found5 = ranks.iter().filter(|rank| **rank <= 5).count() as f64;
        let found10 = ranks.iter().filter(|rank| **rank <= 10).count() as f64;
        recall5 += found5 / relevant.len() as f64;
        recall10 += found10 / relevant.len() as f64;
        mrr += ranks
            .iter()
            .min()
            .map(|rank| 1.0 / *rank as f64)
            .unwrap_or(0.0);
        let top5: Vec<&RetrievalHit> = hits.iter().take(5).collect();
        if !top5.is_empty() {
            let matched = top5
                .iter()
                .filter(|hit| key_of(ids, hit).is_some_and(|key| relevant.contains(key)))
                .count();
            context += matched as f64 / top5.len() as f64;
            precision5 += matched as f64 / 5.0;
        }
        // NDCG@10 with binary gains and the ideal ranking bounded by the
        // number of relevant documents actually in the corpus.
        let dcg: f64 = hits
            .iter()
            .take(10)
            .enumerate()
            .filter(|(_, hit)| key_of(ids, hit).is_some_and(|key| relevant.contains(key)))
            .map(|(index, _)| 1.0 / ((index as f64 + 2.0).log2()))
            .sum();
        let ideal: f64 = (0..relevant.len().min(10))
            .map(|index| 1.0 / ((index as f64 + 2.0).log2()))
            .sum();
        if ideal > 0.0 {
            ndcg10 += dcg / ideal;
        }
        let mut seen = BTreeSet::new();
        let mut duplicate = 0usize;
        for hit in &hits {
            if !seen.insert(normalized(hit)) {
                duplicate += 1;
            }
        }
        if !hits.is_empty() {
            duplicates += duplicate as f64 / hits.len() as f64;
        }
        if found10 < relevant.len() as f64 {
            let ranks: Vec<usize> = ranks.clone();
            misses.push(RetrievalBenchmarkMiss {
                text: case.text.clone(),
                relevant_ranks: case
                    .relevant
                    .iter()
                    .map(|key| (key.clone(), rank(&hits, ids, key)))
                    .collect(),
                top_keys: hits
                    .iter()
                    .take(3)
                    .filter_map(|hit| key_of(ids, hit).map(str::to_string))
                    .collect(),
                reason: classify_miss(case, benchmark, &ranks),
                category: case.category.clone(),
            });
        }
        queries += 1;
    }
    if queries == 0 {
        return Err(KhemnoraError::Invalid(
            "benchmark language has no cases".to_string(),
        ));
    }
    let count = queries as f64;
    Ok(RetrievalBenchmarkMetrics {
        queries,
        recall_at_5: recall5 / count,
        recall_at_10: recall10 / count,
        mrr: mrr / count,
        context_relevance: context / count,
        precision_at_5: precision5 / count,
        ndcg_at_10: ndcg10 / count,
        duplicate_retrieval_rate: duplicates / count,
        mean_latency_ms: latency / count,
        misses,
    })
}

/// Run a benchmark in a disposable in-memory vault with default options.
pub fn evaluate_retrieval_benchmark(
    benchmark: &RetrievalBenchmark,
    embedder: &dyn Embedder,
    mode: SearchMode,
) -> Result<RetrievalBenchmarkReport> {
    evaluate_retrieval_benchmark_with(
        benchmark,
        embedder,
        mode,
        &RetrievalBenchmarkOptions::default(),
    )
}

/// Run a benchmark with explicit page size and diversification options.
pub fn evaluate_retrieval_benchmark_with(
    benchmark: &RetrievalBenchmark,
    embedder: &dyn Embedder,
    mode: SearchMode,
    options: &RetrievalBenchmarkOptions,
) -> Result<RetrievalBenchmarkReport> {
    benchmark.validate()?;
    if options.limit == 0 || options.limit > 100 {
        return Err(KhemnoraError::Invalid(
            "benchmark limit must be between 1 and 100".to_string(),
        ));
    }
    let mut store = Store::open_in_memory()?;
    store.migrate()?;
    let mut ids = BTreeMap::new();
    for document in &benchmark.documents {
        let memory = store.create_memory(
            &NewMemory::new(MemoryKind::Semantic, document.content.clone()),
            "evaluation",
        )?;
        ids.insert(document.key.clone(), memory.id);
    }
    let indexing_started = Instant::now();
    store.reindex(embedder)?;
    let indexing_latency_ms = indexing_started.elapsed().as_secs_f64() * 1_000.0;
    let embedding_storage_bytes: i64 = store.conn.query_row(
        "SELECT COALESCE(SUM(LENGTH(vector)), 0) FROM memory_embeddings WHERE model = ?1",
        rusqlite::params![embedder.model_id()],
        |row| row.get(0),
    )?;
    let overall = measure(&store, benchmark, &ids, mode, None, embedder, options)?;
    let mut by_language = BTreeMap::new();
    for language in benchmark
        .cases
        .iter()
        .filter_map(|case| case.language.clone())
        .collect::<BTreeSet<_>>()
    {
        by_language.insert(
            language.clone(),
            measure(
                &store,
                benchmark,
                &ids,
                mode,
                Some(&language),
                embedder,
                options,
            )?,
        );
    }
    Ok(RetrievalBenchmarkReport {
        benchmark: benchmark.name.clone(),
        mode: mode.as_str().to_string(),
        options: options.clone(),
        embedding: Some(BenchmarkEmbedding {
            model_id: embedder.model_id().to_string(),
            dimensions: embedder.dimensions(),
            semantic: !embedder.model_id().starts_with("khemnora-hash"),
        }),
        indexing_latency_ms,
        embedding_storage_bytes: embedding_storage_bytes.max(0) as usize,
        overall,
        by_language,
    })
}

/// The checked-in Thai/English corpus: unspaced Thai, compounds, mixed
/// scripts, English, and one exact duplicate pair.
/// Compare a run with a baseline, per group and per metric.
///
/// Relevance metrics are higher-is-better; duplicate rate is lower-is-better.
/// A language group that disappeared from the current run is reported as a
/// regression instead of being silently dropped. Reports with a different
/// mode, search options or embedder are marked incomparable.
pub fn compare_benchmark_reports(
    current: &RetrievalBenchmarkReport,
    baseline: &RetrievalBenchmarkReport,
    tolerance: f64,
) -> BenchmarkComparison {
    let tolerance = tolerance.max(0.0);
    let mut incomparable = None;
    if current.mode != baseline.mode {
        incomparable = Some(format!(
            "different search mode: {} vs {}",
            current.mode, baseline.mode
        ));
    } else if current.options != baseline.options {
        incomparable = Some("different search options".to_string());
    } else if current.embedding != baseline.embedding {
        incomparable = Some(format!(
            "different embedder: {:?} vs {:?}",
            current.embedding, baseline.embedding
        ));
    }
    if incomparable.is_some() {
        return BenchmarkComparison {
            regressions: Vec::new(),
            incomparable,
        };
    }

    let mut regressions = Vec::new();
    compare_metrics(
        "overall",
        &current.overall,
        &baseline.overall,
        tolerance,
        &mut regressions,
    );
    for (group, baseline_metrics) in &baseline.by_language {
        match current.by_language.get(group) {
            Some(current_metrics) => compare_metrics(
                group,
                current_metrics,
                baseline_metrics,
                tolerance,
                &mut regressions,
            ),
            None => {
                for metric in RELEVANCE_METRICS {
                    regressions.push(BenchmarkRegression {
                        group: group.clone(),
                        metric: metric.to_string(),
                        baseline: metric_of(baseline_metrics, metric),
                        current: None,
                    });
                }
            }
        }
    }
    BenchmarkComparison {
        regressions,
        incomparable: None,
    }
}

const RELEVANCE_METRICS: [&str; 5] = [
    "recall_at_5",
    "recall_at_10",
    "mrr",
    "precision_at_5",
    "ndcg_at_10",
];

fn metric_of(metrics: &RetrievalBenchmarkMetrics, metric: &str) -> f64 {
    match metric {
        "recall_at_5" => metrics.recall_at_5,
        "recall_at_10" => metrics.recall_at_10,
        "mrr" => metrics.mrr,
        "precision_at_5" => metrics.precision_at_5,
        "ndcg_at_10" => metrics.ndcg_at_10,
        _ => 0.0,
    }
}

fn compare_metrics(
    group: &str,
    current: &RetrievalBenchmarkMetrics,
    baseline: &RetrievalBenchmarkMetrics,
    tolerance: f64,
    regressions: &mut Vec<BenchmarkRegression>,
) {
    for metric in RELEVANCE_METRICS {
        let before = metric_of(baseline, metric);
        let after = metric_of(current, metric);
        if after + tolerance < before {
            regressions.push(BenchmarkRegression {
                group: group.to_string(),
                metric: metric.to_string(),
                baseline: before,
                current: Some(after),
            });
        }
    }
    if current.duplicate_retrieval_rate > baseline.duplicate_retrieval_rate + tolerance {
        regressions.push(BenchmarkRegression {
            group: group.to_string(),
            metric: "duplicate_retrieval_rate".to_string(),
            baseline: baseline.duplicate_retrieval_rate,
            current: Some(current.duplicate_retrieval_rate),
        });
    }
}

pub fn builtin_thai_english_benchmark() -> RetrievalBenchmark {
    let document = |key: &str, content: &str| RetrievalBenchmarkDocument {
        key: key.to_string(),
        content: content.to_string(),
    };
    let case = |text: &str, relevant: &[&str], language: &str| RetrievalBenchmarkCase {
        text: text.to_string(),
        relevant: relevant.iter().map(|key| (*key).to_string()).collect(),
        language: Some(language.to_string()),
        category: None,
    };
    RetrievalBenchmark {
        name: "khemnora-thai-english-retrieval-v1".to_string(),
        documents: vec![
            document("bangkok", "กรุงเทพเป็นเมืองหลวงของประเทศไทย"),
            document("bangkok-duplicate", "กรุงเทพเป็นเมืองหลวงของประเทศไทย"),
            document("chiang-mai", "เชียงใหม่เป็นเมืองทางภาคเหนือของไทย"),
            document("thai-spacing", "ภาษาไทยไม่มีการเว้นวรรคระหว่างคำ"),
            document("sqlite", "SQLite เก็บฐานข้อมูลไว้ในไฟล์เดียว"),
            document("rust-ownership", "Rust ownership prevents data races"),
            document(
                "rust-borrowing",
                "Rust borrowing checks references at compile time",
            ),
            document("backup", "การสำรองข้อมูลสำคัญมากก่อนอัปเกรดฐานข้อมูล"),
            document("long-memory", "ความจำระยะยาวเก็บความรู้ที่ใช้บ่อย"),
            document("short-memory", "ความจำระยะสั้นใช้ชั่วคราวแล้วลืม"),
            document("mcp", "MCP server communicates over stdio"),
            document("installer", "ตัวติดตั้ง Windows ใช้ MSI หรือ NSIS"),
            document("checksum", "ตรวจสอบ checksum หลังดาวน์โหลด"),
            document("embedding-en", "embedding model helps semantic search"),
            document("embedding-th", "โมเดล embedding ช่วยค้นหาตามความหมาย"),
            // Parallel English/Thai documents used by cross-language cases.
            document("bangkok-en", "Bangkok is the capital of Thailand."),
            document(
                "backup-en",
                "Back up important data before upgrading the database.",
            ),
            document(
                "long-memory-en",
                "Long-term memory keeps frequently used knowledge.",
            ),
        ],
        cases: vec![
            case("เมืองหลวงประเทศไทย", &["bangkok", "bangkok-duplicate"], "th"),
            case("เชียงใหม่ ภาคเหนือ", &["chiang-mai"], "th"),
            case("ภาษาไทย เว้นวรรค", &["thai-spacing"], "th"),
            case("SQLite ฐานข้อมูล", &["sqlite"], "mixed"),
            case("Rust data races ownership", &["rust-ownership"], "en"),
            case("Rust references compile time", &["rust-borrowing"], "en"),
            case("สำรองข้อมูล ก่อน อัปเกรด", &["backup"], "th"),
            case("ความจำระยะยาว", &["long-memory"], "th"),
            case("ความจำ ระยะยาว", &["long-memory"], "th"),
            case("MCP stdio", &["mcp"], "en"),
            case("ตัวติดตั้ง Windows", &["installer"], "mixed"),
            case("checksum ดาวน์โหลด", &["checksum"], "mixed"),
            case(
                "embedding semantic search",
                &["embedding-en", "embedding-th"],
                "en",
            ),
            case("Thai language spaces", &["thai-spacing"], "en"),
            case(
                "SQLite ความจำ",
                &["sqlite", "long-memory", "short-memory"],
                "mixed",
            ),
            // Cross-language pairs: the query language differs from the
            // relevant document's language. Lexical search is expected to
            // miss these; only a real multilingual embedder can help.
            case("เมืองหลวงประเทศไทย", &["bangkok-en"], "th->en"),
            case("capital of Thailand", &["bangkok"], "en->th"),
            case("สำรองข้อมูลก่อนอัปเกรด", &["backup-en"], "th->en"),
            case("backup data before upgrade", &["backup"], "en->th"),
            case("ความจำระยะยาว", &["long-memory-en"], "th->en"),
            case("long term memory knowledge", &["long-memory"], "en->th"),
        ],
    }
}

/// A harder corpus: paraphrased queries, ambiguous queries with several
/// relevant documents, near-duplicates and Thai/English pairs.
///
/// It is a separate benchmark, so the v1 baseline stays comparable. Relevance
/// labels are deterministic and hand-written; a cross-language case marks only
/// the document in the other language, like v1.
pub fn builtin_paraphrase_benchmark() -> RetrievalBenchmark {
    let document = |key: &str, content: &str| RetrievalBenchmarkDocument {
        key: key.to_string(),
        content: content.to_string(),
    };
    let case = |text: &str, relevant: &[&str], language: &str| RetrievalBenchmarkCase {
        text: text.to_string(),
        relevant: relevant.iter().map(|key| (*key).to_string()).collect(),
        language: Some(language.to_string()),
        category: None,
    };
    RetrievalBenchmark {
        name: "khemnora-thai-english-paraphrase-v2".to_string(),
        documents: vec![
            document("coffee-grind", "Espresso needs a fine grind and a short extraction."),
            document("coffee-water", "Brew coffee with filtered water at about 93 °C."),
            document("thai-tones", "ภาษาไทยมีวรรณยุกต์ห้ารูป"),
            document("thai-tones-en", "Thai has five tone marks."),
            document("rust-result", "Rust's Result type represents success or failure."),
            document(
                "rust-option",
                "Rust's Option type represents a value that may be missing.",
            ),
            document(
                "sqlite-wal",
                "SQLite WAL mode lets many readers and one writer work at the same time.",
            ),
            document(
                "sqlite-backup",
                "Back up a SQLite database with the backup API, not a file copy while it is being written.",
            ),
            document(
                "sqlite-backup-copy",
                "Back up a SQLite database with the backup API, not a file copy while it is being written.",
            ),
            document(
                "sqlite-backup-th",
                "สำรองฐานข้อมูล SQLite ด้วย backup API ไม่ใช่คัดลอกไฟล์ขณะเขียน",
            ),
            document(
                "windows-installer",
                "Windows installers are usually MSI or NSIS packages.",
            ),
            document(
                "windows-installer-th",
                "ตัวติดตั้ง Windows มักเป็นแพ็กเกจ MSI หรือ NSIS",
            ),
            document(
                "backup-321",
                "The 3-2-1 rule keeps three copies of data on two media with one copy off-site.",
            ),
            document("backup-before-upgrade", "Back up before upgrading a database."),
            document("thai-spacing", "ภาษาไทยไม่เว้นวรรคระหว่างคำ"),
            document(
                "embedding-en",
                "Embedding models turn text into vectors for semantic search.",
            ),
            document(
                "embedding-th",
                "โมเดล embedding เปลี่ยนข้อความเป็นเวกเตอร์เพื่อค้นหาตามความหมาย",
            ),
            document("mcp-stdio", "An MCP server can communicate over stdio."),
            document("mcp-http", "MCP also supports HTTP transports for remote servers."),
            document(
                "memory-context",
                "Memory in a language model is limited by its context window.",
            ),
            document(
                "memory-vault",
                "Memory in KHEMNORA is stored locally in a SQLite vault.",
            ),
            document(
                "deploy-rollback",
                "Roll back a deployment before changing the database schema.",
            ),
            document(
                "deploy-schema",
                "Change the database schema before rolling out a new deployment.",
            ),
        ],
        cases: vec![
            case("how fine should the coffee be for espresso", &["coffee-grind"], "en"),
            case("what water temperature for brewing", &["coffee-water"], "en"),
            case("ภาษาไทยมีวรรณยุกต์กี่รูป", &["thai-tones"], "th"),
            case("how many tones does Thai have", &["thai-tones-en"], "en"),
            case("what type represents a missing value in Rust", &["rust-option"], "en"),
            case("Rust success or failure type", &["rust-result"], "en"),
            case(
                "can readers and a writer use SQLite together",
                &["sqlite-wal"],
                "en",
            ),
            case(
                "safe way to copy a database",
                &["sqlite-backup", "sqlite-backup-copy"],
                "en",
            ),
            case("วิธีสำรองฐานข้อมูล sqlite", &["sqlite-backup-th"], "th"),
            case(
                "MSI หรือ NSIS",
                &["windows-installer", "windows-installer-th"],
                "mixed",
            ),
            case("3-2-1 backup rule", &["backup-321"], "en"),
            case("should I back up before updating", &["backup-before-upgrade"], "en"),
            case("Thai writing without spaces", &["thai-spacing"], "en"),
            case("vectors for meaning search", &["embedding-en"], "en"),
            case("ค้นหาตามความหมายด้วยเวกเตอร์", &["embedding-th"], "th"),
            case("MCP over stdio", &["mcp-stdio"], "en"),
            case("MCP remote transport", &["mcp-http"], "en"),
            // Ambiguous queries: several documents are relevant, so a run
            // that returns only one of them has lower recall.
            case("memory", &["memory-context", "memory-vault"], "mixed"),
            case(
                "deploy database",
                &["deploy-rollback", "deploy-schema"],
                "en",
            ),
            // Cross-language cases.
            case("คัดลอกฐานข้อมูลอย่างปลอดภัย", &["sqlite-backup"], "th->en"),
            case("installer package", &["windows-installer-th"], "en->th"),
            case("วรรณยุกต์ภาษาไทย", &["thai-tones-en"], "th->en"),
            case("Thai spaces", &["thai-spacing"], "en->th"),
        ],
    }
}

impl RetrievalBenchmarkMetrics {
    /// Miss counts by computed reason, for a compact failure summary.
    pub fn miss_reasons(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for miss in &self.misses {
            *counts.entry(miss.reason.as_str().to_string()).or_insert(0) += 1;
        }
        counts
    }
}

/// A maintenance-oriented corpus: entities, time, units, scope, incomplete
/// wording, ambiguity, Thai/English and cross-language pairs.
///
/// It is a third benchmark name, so v1 and v2 baselines stay comparable.
/// Relevance labels and categories are hand-written; the miss reason is
/// computed, not labelled.
pub fn builtin_knowledge_maintenance_benchmark() -> RetrievalBenchmark {
    let document = |key: &str, content: &str| RetrievalBenchmarkDocument {
        key: key.to_string(),
        content: content.to_string(),
    };
    let case =
        |text: &str, relevant: &[&str], language: &str, category: &str| RetrievalBenchmarkCase {
            text: text.to_string(),
            relevant: relevant.iter().map(|key| (*key).to_string()).collect(),
            language: Some(language.to_string()),
            category: Some(category.to_string()),
        };
    RetrievalBenchmark {
        name: "khemnora-knowledge-maintenance-v3".to_string(),
        documents: vec![
            document(
                "vault-sqlite",
                "KHEMNORA stores memories in a local SQLite vault.",
            ),
            document(
                "vault-path",
                "The default vault directory is %APPDATA%\\KHEMNORA.",
            ),
            document(
                "backup-api",
                "Use the SQLite backup API to copy a live database.",
            ),
            document(
                "backup-file",
                "Copying a SQLite file while it is written can corrupt the copy.",
            ),
            document("release-042", "The latest public release is v0.4.2."),
            document(
                "release-050",
                "The next public release is planned as v0.5.0.",
            ),
            document(
                "release-internal",
                "Internal milestones 0.4.x are not published.",
            ),
            document("model-smollm", "SmolLM2 135M is a small instruction model."),
            document(
                "model-limit",
                "A 135M model often fails structured JSON output.",
            ),
            document(
                "model-larger",
                "A larger instruction-tuned model is needed for reliable JSON.",
            ),
            document(
                "cancel-token",
                "A cancel token stops generation between tokens.",
            ),
            document(
                "retry-policy",
                "A timeout is not retried, but a malformed JSON reply is retried once.",
            ),
            document("retry-once", "The corrective retry runs at most once."),
            document(
                "pair-advisory",
                "A pair comparison is advisory and never changes either memory.",
            ),
            document(
                "pair-relation",
                "A comparison returns a relation, confidence and evidence.",
            ),
            document(
                "decision",
                "A quality decision is stored separately from the memory.",
            ),
            document(
                "supersede",
                "Marking a memory superseded creates a link; it does not delete the old memory.",
            ),
            document("thai-spacing", "ภาษาไทยไม่เว้นวรรคระหว่างคำ"),
            document("thai-tone", "ภาษาไทยมีวรรณยุกต์ห้ารูป"),
            document("thai-backup", "สำรองฐานข้อมูลก่อนอัปเกรด"),
            document("thai-supersede", "ทำเครื่องหมายว่าเก่าโดยไม่ลบข้อมูลเดิม"),
            document(
                "entity-links",
                "Entity links connect a memory to a person, project or tool.",
            ),
            document(
                "entity-graph",
                "The knowledge graph walks entity links to find related memories.",
            ),
            document(
                "unit-bytes",
                "Context length is measured in tokens, not bytes.",
            ),
            document(
                "unit-seconds",
                "Benchmark latency is reported in milliseconds.",
            ),
            document(
                "scope-project",
                "Project scope limits a claim to one project.",
            ),
            document(
                "scope-global",
                "A global claim is not limited to one project.",
            ),
            document(
                "time-valid",
                "A claim can be valid from one date to another.",
            ),
            document("time-superseded", "An expired claim is kept for history."),
        ],
        cases: vec![
            case(
                "where are memories stored",
                &["vault-sqlite"],
                "en",
                "paraphrase",
            ),
            case(
                "SQLite vault location",
                &["vault-sqlite", "vault-path"],
                "en",
                "ambiguous",
            ),
            case(
                "which release is public now",
                &["release-042"],
                "en",
                "temporal",
            ),
            case("what comes after 0.4.2", &["release-050"], "en", "temporal"),
            case(
                "internal milestone publishing",
                &["release-internal"],
                "en",
                "temporal",
            ),
            case("backup live db", &["backup-api"], "en", "incomplete"),
            case(
                "model JSON",
                &["model-limit", "model-larger"],
                "en",
                "ambiguous",
            ),
            case("small instruction model", &["model-smollm"], "en", "entity"),
            case(
                "stop a running request",
                &["cancel-token"],
                "en",
                "paraphrase",
            ),
            case(
                "retry malformed json",
                &["retry-once", "retry-policy"],
                "en",
                "entity",
            ),
            case("does a timeout retry", &["retry-policy"], "en", "entity"),
            case(
                "pair comparison changes memory",
                &["pair-advisory"],
                "en",
                "paraphrase",
            ),
            case(
                "comparison output fields",
                &["pair-relation"],
                "en",
                "entity",
            ),
            case("decision storage", &["decision"], "en", "entity"),
            case(
                "superseded memory deleted",
                &["supersede"],
                "en",
                "paraphrase",
            ),
            case("วรรณยุกต์ไทย", &["thai-tone"], "th", "thai"),
            case("สำรองข้อมูลก่อนอัปเกรด", &["thai-backup"], "th", "thai"),
            case(
                "Thai has how many tone marks",
                &["thai-tone"],
                "en->th",
                "cross_language",
            ),
            case(
                "backup database before upgrade",
                &["thai-backup"],
                "en->th",
                "cross_language",
            ),
            case(
                "old data is not deleted",
                &["thai-supersede"],
                "en->th",
                "cross_language",
            ),
            case(
                "memory to person or project",
                &["entity-links"],
                "en",
                "entity",
            ),
            case(
                "find related memories by entity",
                &["entity-graph"],
                "en",
                "entity",
            ),
            case("latency unit", &["unit-seconds"], "en", "unit"),
            case("context measured in", &["unit-bytes"], "en", "unit"),
            case("limit claim to project", &["scope-project"], "en", "scope"),
            case("claim date range", &["time-valid"], "en", "time"),
            case("expired claim history", &["time-superseded"], "en", "time"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;
    #[test]
    fn builtin_benchmark_runs_in_both_modes() {
        let benchmark = builtin_thai_english_benchmark();
        benchmark.validate().unwrap();
        let embedder = HashingEmbedder::default();
        let lexical =
            evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Lexical).unwrap();
        let hybrid =
            evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid).unwrap();
        assert_eq!(lexical.overall.queries, benchmark.cases.len());
        assert_eq!(hybrid.overall.queries, benchmark.cases.len());
        assert!(lexical.overall.recall_at_10 > 0.0);
        assert!(hybrid.overall.recall_at_10 > 0.0);
        assert!(lexical.by_language.contains_key("th"));
    }

    #[test]
    fn paraphrase_benchmark_is_valid_and_reports_its_sample_size() {
        let benchmark = builtin_paraphrase_benchmark();
        benchmark.validate().unwrap();
        assert!(benchmark.cases.len() >= 20);
        assert!(benchmark.documents.len() >= 20);
        let embedder = HashingEmbedder::default();
        let report =
            evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid).unwrap();
        assert_eq!(report.overall.queries, benchmark.cases.len());
        assert!(report.overall.recall_at_10 > 0.0);
        // Floors measured with the deterministic hashing embedder in hybrid
        // mode, with a margin; a real drop in paraphrase or ambiguity handling
        // fails here even though v1 is unchanged.
        assert!(report.overall.recall_at_10 >= 0.80, "{:?}", report.overall);
        assert!(report.overall.mrr >= 0.75, "{:?}", report.overall);
        assert!(report.overall.ndcg_at_10 >= 0.75, "{:?}", report.overall);
        assert!(report.by_language.contains_key("th->en"));
        assert!(report.by_language.contains_key("en->th"));
        // The two corpora stay separate so a v1 baseline stays comparable.
        assert_ne!(benchmark.name, builtin_thai_english_benchmark().name);
    }

    #[test]
    fn knowledge_maintenance_benchmark_is_valid_and_classifies_misses() {
        let benchmark = builtin_knowledge_maintenance_benchmark();
        benchmark.validate().unwrap();
        assert!(benchmark.cases.len() >= 25);
        assert!(benchmark.cases.iter().all(|case| case.category.is_some()));
        let embedder = HashingEmbedder::default();
        let report =
            evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid).unwrap();
        assert_eq!(report.overall.queries, benchmark.cases.len());
        assert!(report.overall.recall_at_10 > 0.0);
        // Every miss carries a computed reason and the hand-written category.
        for miss in &report.overall.misses {
            assert!(miss.category.is_some(), "{miss:?}");
            assert!(
                matches!(
                    miss.reason,
                    MissReason::RankedBelowCutoff
                        | MissReason::CrossLanguage
                        | MissReason::PartialAmbiguity
                        | MissReason::LexicalGap
                ),
                "{miss:?}"
            );
        }
        // The cross-language samples are labelled, so their misses must be
        // classified as cross-language rather than as a generic lexical gap.
        let cross_language_misses = report
            .overall
            .misses
            .iter()
            .filter(|miss| miss.category.as_deref() == Some("cross_language"));
        for miss in cross_language_misses {
            assert_eq!(miss.reason, MissReason::CrossLanguage, "{miss:?}");
        }
        let reasons = report.overall.miss_reasons();
        assert!(reasons.values().sum::<usize>() == report.overall.misses.len());
        assert_ne!(benchmark.name, builtin_paraphrase_benchmark().name);
    }

    #[test]
    fn miss_classification_uses_ranks_scripts_and_ambiguity() {
        let benchmark = builtin_knowledge_maintenance_benchmark();
        let case = |text: &str, relevant: &[&str]| RetrievalBenchmarkCase {
            text: text.to_string(),
            relevant: relevant.iter().map(|key| (*key).to_string()).collect(),
            language: None,
            category: None,
        };
        assert_eq!(
            classify_miss(&case("anything", &["vault-sqlite"]), &benchmark, &[12]),
            MissReason::RankedBelowCutoff
        );
        assert_eq!(
            classify_miss(&case("Thai tone marks", &["thai-tone"]), &benchmark, &[]),
            MissReason::CrossLanguage
        );
        assert_eq!(
            classify_miss(
                &case("memory", &["vault-sqlite", "vault-path"]),
                &benchmark,
                &[2]
            ),
            MissReason::PartialAmbiguity
        );
        assert_eq!(
            classify_miss(
                &case("unrelated wording", &["vault-sqlite"]),
                &benchmark,
                &[]
            ),
            MissReason::LexicalGap
        );
    }

    fn metrics(recall10: f64, mrr: f64) -> RetrievalBenchmarkMetrics {
        RetrievalBenchmarkMetrics {
            queries: 2,
            recall_at_5: recall10,
            recall_at_10: recall10,
            mrr,
            context_relevance: recall10,
            precision_at_5: recall10 / 5.0,
            ndcg_at_10: recall10,
            duplicate_retrieval_rate: 0.0,
            mean_latency_ms: 1.0,
            misses: Vec::new(),
        }
    }

    fn report(
        overall: RetrievalBenchmarkMetrics,
        th: RetrievalBenchmarkMetrics,
    ) -> RetrievalBenchmarkReport {
        let mut by_language = BTreeMap::new();
        by_language.insert("th".to_string(), th);
        RetrievalBenchmarkReport {
            benchmark: "test".to_string(),
            mode: "hybrid".to_string(),
            options: RetrievalBenchmarkOptions::default(),
            embedding: Some(BenchmarkEmbedding {
                model_id: "hashing".to_string(),
                dimensions: 256,
                semantic: false,
            }),
            indexing_latency_ms: 1.0,
            embedding_storage_bytes: 100,
            overall,
            by_language,
        }
    }

    #[test]
    fn identical_reports_compare_clean() {
        let baseline = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        let comparison = compare_benchmark_reports(&baseline, &baseline, 0.0);
        assert!(comparison.is_clean(), "{comparison:?}");
    }

    #[test]
    fn a_group_regression_is_reported_even_when_the_average_improves() {
        let baseline = report(metrics(0.5, 0.5), metrics(0.8, 0.8));
        let current = report(metrics(0.9, 0.9), metrics(0.4, 0.2));
        let comparison = compare_benchmark_reports(&current, &baseline, 0.01);
        assert!(comparison.incomparable.is_none());
        assert!(
            comparison
                .regressions
                .iter()
                .all(|regression| regression.group == "th"),
            "overall improved; only the th group regressed: {:?}",
            comparison.regressions
        );
        assert!(comparison
            .regressions
            .iter()
            .any(
                |regression| regression.metric == "recall_at_10" && regression.current == Some(0.4)
            ));
    }

    #[test]
    fn a_missing_group_is_a_regression_not_a_silent_drop() {
        let baseline = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        let mut current = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        current.by_language.clear();
        let comparison = compare_benchmark_reports(&current, &baseline, 0.0);
        assert!(!comparison.regressions.is_empty());
        assert!(comparison
            .regressions
            .iter()
            .all(|regression| regression.group == "th" && regression.current.is_none()));
    }

    #[test]
    fn different_embedders_are_incomparable() {
        let baseline = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        let mut current = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        current.embedding = Some(BenchmarkEmbedding {
            model_id: "nomic-embed-text-v1.5".to_string(),
            dimensions: 768,
            semantic: true,
        });
        let comparison = compare_benchmark_reports(&current, &baseline, 0.0);
        assert!(comparison.regressions.is_empty());
        assert!(comparison
            .incomparable
            .as_deref()
            .is_some_and(|reason| reason.contains("different embedder")));
    }

    /// v0.4.9 baseline with the hashing embedder. Floors are slightly below the
    /// measured values so formatting noise cannot fail the build, but a real
    /// per-group regression does.
    #[test]
    fn builtin_hashing_hybrid_keeps_v049_group_floors() {
        let benchmark = builtin_thai_english_benchmark();
        let embedder = HashingEmbedder::default();
        let report =
            evaluate_retrieval_benchmark(&benchmark, &embedder, SearchMode::Hybrid).unwrap();
        let floor = |group: Option<&str>, metric: &str, minimum: f64| {
            let metrics = match group {
                Some(group) => report.by_language.get(group).unwrap_or_else(|| {
                    panic!(
                        "missing group {group}; have {:?}",
                        report.by_language.keys()
                    )
                }),
                None => &report.overall,
            };
            let value = metric_of(metrics, metric);
            assert!(
                value >= minimum,
                "{} {metric} regressed: {value:.4} < {minimum:.4}",
                group.unwrap_or("overall")
            );
        };
        floor(None, "recall_at_5", 0.75);
        floor(None, "recall_at_10", 0.85);
        floor(None, "mrr", 0.66);
        floor(None, "ndcg_at_10", 0.70);
        floor(Some("en"), "recall_at_10", 0.79);
        floor(Some("th"), "recall_at_10", 0.99);
        floor(Some("th"), "mrr", 0.99);
        floor(Some("th->en"), "recall_at_10", 0.99);
        floor(Some("th->en"), "mrr", 0.20);
        floor(Some("en->th"), "recall_at_10", 0.32);
        floor(Some("en->th"), "mrr", 0.03);
        floor(Some("mixed"), "recall_at_10", 0.99);
    }

    #[test]
    fn repeated_runs_report_spread_instead_of_one_favorable_number() {
        let reports = vec![
            report(metrics(0.6, 0.5), metrics(0.6, 0.4)),
            report(metrics(0.8, 0.7), metrics(0.9, 0.6)),
            report(metrics(0.7, 0.6), metrics(0.75, 0.5)),
        ];
        let variance = benchmark_variance(&reports).unwrap();
        assert_eq!(variance.runs, 3);
        assert!((variance.overall_recall_at_10.min - 0.6).abs() < 1e-9);
        assert!((variance.overall_recall_at_10.mean - 0.7).abs() < 1e-9);
        assert!((variance.overall_recall_at_10.max - 0.8).abs() < 1e-9);
        assert!((variance.overall_recall_at_10.spread() - 0.2).abs() < 1e-9);
        let thai = variance.by_language_recall_at_10.get("th").unwrap();
        assert!((thai.min - 0.6).abs() < 1e-9);
        assert!((thai.max - 0.9).abs() < 1e-9);
        assert!(!variance.is_stable());
    }

    #[test]
    fn identical_runs_are_stable_and_mixed_runs_are_rejected() {
        let one = report(metrics(0.8, 0.7), metrics(0.6, 0.5));
        let variance = benchmark_variance(&[one.clone(), one.clone()]).unwrap();
        assert!(variance.is_stable());

        let mut different = one;
        different.mode = "lexical".to_string();
        let error = benchmark_variance(&[different, report(metrics(0.8, 0.7), metrics(0.6, 0.5))])
            .unwrap_err();
        assert!(error.to_string().contains("same mode"), "{error}");
    }
}
