import { useCallback, useState } from "react";
import { useI18n } from "../i18n";
import { MemoryQualityPanel } from "../components/MemoryQualityPanel";
import KnowledgeBrowser from "./KnowledgeBrowser";
import KnowledgeExplorer from "./KnowledgeExplorer";
import KnowledgeSpaces from "./KnowledgeSpaces";
import MemoryExplorer from "./MemoryExplorer";
import ProjectWorkspace from "./ProjectWorkspace";

type KnowledgeTab = "memories" | "spaces" | "documents" | "projects" | "explore" | "quality";

/**
 * One Knowledge area instead of three competing navigation entries.
 * The existing pages keep their own headers and behavior.
 */
export default function KnowledgeHub() {
  const { t } = useI18n();
  const [tab, setTab] = useState<KnowledgeTab>("memories");
  // Set when a quality issue asks to open one memory in the explorer.
  const [pendingMemory, setPendingMemory] = useState<string | null>(null);
  // Keep the quality panel mounted once opened so inspecting a memory and
  // coming back keeps its filters and AI comparison instead of rescanning.
  const [qualityVisited, setQualityVisited] = useState(false);
  const tabs: KnowledgeTab[] = [
    "memories",
    "spaces",
    "documents",
    "projects",
    "explore",
    "quality",
  ];
  const clearPending = useCallback(() => setPendingMemory(null), []);

  return (
    <>
      <div
        className="section-tabs"
        role="tablist"
        aria-label={t("nav.knowledge")}
      >
        {tabs.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`knowledge-tab-${id}`}
            aria-selected={tab === id}
            aria-controls={`knowledge-panel-${id}`}
            className={`section-tab${tab === id ? " active" : ""}`}
            onClick={() => {
              setTab(id);
              if (id === "quality") setQualityVisited(true);
            }}
          >
            {t(`knowledge.tab.${id}`)}
          </button>
        ))}
      </div>
      <div
        id={`knowledge-panel-${tab}`}
        role="tabpanel"
        aria-labelledby={`knowledge-tab-${tab}`}
        className="stack"
      >
        {tab === "memories" ? (
          <MemoryExplorer
            initialMemoryId={pendingMemory}
            onInitialMemoryOpened={clearPending}
          />
        ) : null}
        {tab === "spaces" ? <KnowledgeSpaces /> : null}
        {tab === "documents" ? <KnowledgeBrowser /> : null}
        {tab === "projects" ? <ProjectWorkspace /> : null}
        {tab === "explore" ? (
          <KnowledgeExplorer
            onOpenMemory={(id) => {
              setPendingMemory(id);
              setTab("memories");
            }}
          />
        ) : null}
        {tab === "quality" || qualityVisited ? (
          <div hidden={tab !== "quality"}>
            <MemoryQualityPanel
              onOpenMemory={(id) => {
                setPendingMemory(id);
                setTab("memories");
              }}
            />
          </div>
        ) : null}
      </div>
    </>
  );
}
