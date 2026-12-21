import { useState } from "react";
import { useI18n } from "../i18n";
import AgentActivity from "./AgentActivity";
import Timeline from "./Timeline";

type ActivityTab = "recent" | "audit";

/** What changed in the knowledge space, and what the system did. */
export default function ActivityHub() {
  const { t } = useI18n();
  const [tab, setTab] = useState<ActivityTab>("recent");
  const tabs: ActivityTab[] = ["recent", "audit"];

  return (
    <>
      <div className="section-tabs" role="tablist" aria-label={t("nav.activity")}>
        {tabs.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`activity-tab-${id}`}
            aria-selected={tab === id}
            aria-controls={`activity-panel-${id}`}
            className={`section-tab${tab === id ? " active" : ""}`}
            onClick={() => setTab(id)}
          >
            {t(`activity.tab.${id}`)}
          </button>
        ))}
      </div>
      <div
        id={`activity-panel-${tab}`}
        role="tabpanel"
        aria-labelledby={`activity-tab-${tab}`}
        className="stack"
      >
        {tab === "recent" ? <Timeline /> : null}
        {tab === "audit" ? <AgentActivity /> : null}
      </div>
    </>
  );
}
