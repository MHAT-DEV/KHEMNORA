import { useState } from "react";
import { useI18n } from "../i18n";
import ContextBuilder from "./ContextBuilder";
import SearchExplorer from "./SearchExplorer";

type SearchTab = "search" | "context";

/** Discovery and contextual retrieval live together. */
export default function SearchHub() {
  const { t } = useI18n();
  const [tab, setTab] = useState<SearchTab>("search");
  const tabs: SearchTab[] = ["search", "context"];

  return (
    <>
      <div className="section-tabs" role="tablist" aria-label={t("nav.search")}>
        {tabs.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`search-tab-${id}`}
            aria-selected={tab === id}
            aria-controls={`search-panel-${id}`}
            className={`section-tab${tab === id ? " active" : ""}`}
            onClick={() => setTab(id)}
          >
            {t(`search.tab.${id}`)}
          </button>
        ))}
      </div>
      <div
        id={`search-panel-${tab}`}
        role="tabpanel"
        aria-labelledby={`search-tab-${tab}`}
        className="stack"
      >
        {tab === "search" ? <SearchExplorer /> : null}
        {tab === "context" ? <ContextBuilder /> : null}
      </div>
    </>
  );
}
