import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  KnowledgeDocumentView,
  KnowledgeEngineStatus,
  KnowledgePackView,
  KnowledgeSearchResult,
  KnowledgeSourceStatus,
} from "../types";
import KnowledgeEngine from "./KnowledgeEngine";

const apiMock = vi.hoisted(() => ({
  knowledgeStatus: vi.fn(),
  knowledgeSources: vi.fn(),
  knowledgePacks: vi.fn(),
  knowledgeAddSource: vi.fn(),
  knowledgeUpdateSource: vi.fn(),
  knowledgeVerifySource: vi.fn(),
  knowledgeVerifyAll: vi.fn(),
  knowledgeRebuildSource: vi.fn(),
  knowledgeRollbackSource: vi.fn(),
  knowledgeSetSourceEnabled: vi.fn(),
  knowledgeRemoveSource: vi.fn(),
  knowledgeRecover: vi.fn(),
  knowledgeSearch: vi.fn(),
  knowledgeRead: vi.fn(),
}));

vi.mock("../api", () => ({ api: apiMock }));

const provenance = {
  source_id: "src_fixture",
  source_name: "Fixture Repo",
  origin: "https://example.invalid/owner/fixture.git",
  revision: "0123456789abcdef0123456789abcdef01234567",
  generation: 2,
  path: "src/lib.rs",
  content_hash: "hash-fixture",
  license: "MIT",
  index_revision: "src_fixture:2",
  trust: "external_untrusted",
};

const pack: KnowledgePackView["pack"] = {
  pack_id: "pack_fixture",
  name: "Fixture Pack",
  description: "Read-only fixture knowledge.",
  category: "code",
  pack_type: "code",
  supported_languages: ["rust"],
  supported_formats: ["rust"],
  extraction_schema_version: 1,
  content_fingerprint: "fingerprint-fixture",
  license: "MIT",
  provenance,
};

const status: KnowledgeEngineStatus = {
  root: "/tmp/vault/knowledge-engine",
  read_only_engine: true,
  read_only_enforced: true,
  schema_version: 2,
  extraction_schema_version: 2,
  source_count: 1,
  enabled_sources: 1,
  snapshot_count: 2,
  document_count: 12,
  symbol_count: 30,
  chunk_count: 24,
  design_token_count: 4,
  cache_entries: 2,
  active_snapshots: ["src_fixture:2"],
  extraction_strategy: "tree-sitter-ast-with-lexical-fallback",
  parser_registry_version: "tree-sitter-registry-v1",
  supported_parsers: ["rust", "typescript", "javascript", "python"],
  embedding_provider: {
    provider: "hashed",
    configured_provider: "hashed",
    model_id: "khemnora-hash-v1-256",
    model_version: "hashing-v1",
    dimensions: 256,
    tokenizer: "unicode-words+char-trigrams",
    learned: false,
    status: "fallback_active",
    fallback_reason: null,
    configured_model_path: null,
    max_input_chars: 8000,
    max_batch: 64,
    max_concurrent_requests: 4,
    query_prefix: "",
    document_prefix: "",
  },
  cache: {
    entries: 2,
    limit: 256,
    hits: 4,
    misses: 7,
    evictions: 0,
    shared: true,
    scopes: 1,
  },
};

const sourceStatus: KnowledgeSourceStatus = {
  source: {
    schema_version: 1,
    source_id: "src_fixture",
    name: "Fixture Repo",
    origin: "https://example.invalid/owner/fixture.git",
    kind: "git_remote",
    tracking_ref: "main",
    pinned_revision: null,
    enabled: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-02T00:00:00Z",
    last_checked_at: "2026-01-02T00:00:00Z",
    last_error: null,
    license: "MIT",
    next_generation: 3,
    active_generation: 2,
    previous_generation: 1,
    snapshots: [],
    last_stats: {
      files_scanned: 12,
      indexed_files: 11,
      skipped_files: 1,
      incremental: true,
      ast_files: 4,
      lexical_fallback_files: 1,
      parser_failures: 0,
      syntax_error_files: 1,
      reference_count: 9,
      import_count: 3,
      extraction_strategy: "tree-sitter-ast-with-lexical-fallback",
    },
    skipped: [],
    pack,
  },
  revision: "0123456789abcdef0123456789abcdef01234567",
  generation: 2,
  snapshot_present: true,
  integrity_ok: true,
  read_only: true,
  snapshot_count: 2,
  can_rollback: true,
  detail: "2 snapshots",
};

const searchResult: KnowledgeSearchResult = {
  hits: [
    {
      provenance,
      language: "rust",
      category: "code",
      title: "lib.rs",
      snippet: "pub fn read_only_search(query: &str) -> usize",
      line_start: 1,
      line_end: 3,
      score: 0.9,
      fused_score: 0.9,
      bm25_rank: 1,
      vector_similarity: 0.7,
      exact_symbol: "read_only_search",
      channels: ["lexical", "vector", "symbol"],
      symbols: [],
      design_tokens: [],
      read_only: true,
      untrusted_content: true,
    },
  ],
  candidate_count: 3,
  sources_searched: 1,
  cache_hit: false,
  cache_key: "cache-key",
  index_revision: "revision",
  read_only: true,
};

const document: KnowledgeDocumentView = {
  provenance,
  language: "rust",
  category: "code",
  title: "lib.rs",
  content: "pub fn read_only_search(query: &str) -> usize { query.len() }",
  line_count: 1,
  symbols: [],
  design_tokens: [],
  read_only: true,
  untrusted_content: true,
};

describe("KnowledgeEngine", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    apiMock.knowledgeStatus.mockResolvedValue(status);
    apiMock.knowledgeSources.mockResolvedValue([sourceStatus]);
    apiMock.knowledgePacks.mockResolvedValue([
      {
        source_id: "src_fixture",
        installed: true,
        enabled: true,
        integrity_ok: true,
        active_revision: provenance.revision,
        generation: 2,
        pack,
      },
    ]);
    apiMock.knowledgeAddSource.mockResolvedValue(sourceStatus.source);
    apiMock.knowledgeVerifyAll.mockResolvedValue([]);
    apiMock.knowledgeRecover.mockResolvedValue({
      staging_directories_removed: 0,
      orphan_snapshots_removed: 0,
      sources_recovered: [],
      sources_failed: [],
    });
    apiMock.knowledgeSearch.mockResolvedValue(searchResult);
    apiMock.knowledgeRead.mockResolvedValue(document);
  });

  it("shows engine status, sources, provenance and read-only badges", async () => {
    render(<KnowledgeEngine />);
    expect(await screen.findByText("Engine status")).toBeInTheDocument();
    expect(screen.getAllByText("Read-only snapshots").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Write protection enforced").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Fixture Repo").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Integrity verified").length).toBeGreaterThan(0);
    expect(screen.getByText("Fixture Pack")).toBeInTheDocument();
    expect(screen.queryByText("No knowledge sources yet.")).not.toBeInTheDocument();
    expect(screen.getByText("Hashed-vector fallback")).toBeInTheDocument();
    expect(screen.getByText("Query cache")).toBeInTheDocument();
    expect(screen.getByText("tree-sitter-ast-with-lexical-fallback")).toBeInTheDocument();
    expect(screen.getByText(/AST files/)).toBeInTheDocument();
  });

  it("adds a source with trimmed fields and refreshes state", async () => {
    render(<KnowledgeEngine />);
    await screen.findByText("Engine status");
    fireEvent.change(screen.getByPlaceholderText(/https:\/\/host\/owner\/repo.git/), {
      target: { value: "  https://example.invalid/owner/new.git  " },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add source" }));
    await waitFor(() =>
      expect(apiMock.knowledgeAddSource).toHaveBeenCalledWith({
        origin: "https://example.invalid/owner/new.git",
        name: null,
        reference: null,
      }),
    );
    expect(apiMock.knowledgeStatus).toHaveBeenCalledTimes(2);
  });

  it("searches external knowledge and opens a read-only document", async () => {
    render(<KnowledgeEngine />);
    await screen.findByText("Engine status");
    fireEvent.change(screen.getByLabelText("Search knowledge"), {
      target: { value: "read only search" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(await screen.findByText(/pub fn read_only_search/)).toBeInTheDocument();
    expect(apiMock.knowledgeSearch).toHaveBeenCalledWith({
      text: "read only search",
      mode: "hybrid",
      limit: 10,
    });
    expect(screen.getAllByText("Untrusted external content").length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(await screen.findByText("Document: src/lib.rs")).toBeInTheDocument();
    expect(apiMock.knowledgeRead).toHaveBeenCalledWith("src_fixture", "src/lib.rs");
    expect(screen.getAllByText("Untrusted external content").length).toBeGreaterThan(0);
  });

  it("shows empty states when no sources or hits exist", async () => {
    apiMock.knowledgeSources.mockResolvedValue([]);
    apiMock.knowledgePacks.mockResolvedValue([]);
    apiMock.knowledgeSearch.mockResolvedValue({
      ...searchResult,
      hits: [],
      candidate_count: 0,
    });
    render(<KnowledgeEngine />);
    expect(await screen.findByText("No knowledge sources yet.")).toBeInTheDocument();
    expect(screen.getByText("No knowledge packs installed.")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Search knowledge"), {
      target: { value: "missing" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(await screen.findByText("No matching knowledge.")).toBeInTheDocument();
  });
});
