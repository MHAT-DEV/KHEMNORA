import { useState } from "react";
import { useI18n } from "../i18n";
import KnowledgeBrowser from "./KnowledgeBrowser";
import KnowledgeSpaces from "./KnowledgeSpaces";
import MemoryExplorer from "./MemoryExplorer";
import ProjectWorkspace from "./ProjectWorkspace";

type KnowledgeTab = "memories" | "spaces" | "documents" | "projects";

/**
 * One Knowledge area instead of three competing navigation entries.
 * The existing pages keep their own headers and behavior.
 */
export default function KnowledgeHub() {
  const { t } = useI18n();
  const [tab, setTab] = useState<KnowledgeTab>("memories");
  const tabs: KnowledgeTab[] = ["memories", "spaces", "documents", "projects"];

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
            onClick={() => setTab(id)}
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
        {tab === "memories" ? <MemoryExplorer /> : null}
        {tab === "spaces" ? <KnowledgeSpaces /> : null}
        {tab === "documents" ? <KnowledgeBrowser /> : null}
        {tab === "projects" ? <ProjectWorkspace /> : null}
      </div>
    </>
  );
}
