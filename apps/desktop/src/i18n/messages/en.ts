import { activity } from "./en/activity";
import { common } from "./en/common";
import { context } from "./en/context";
import { dashboard } from "./en/dashboard";
import { graph } from "./en/graph";
import { integrations } from "./en/integrations";
import { knowledge } from "./en/knowledge";
import { memoryExplorer } from "./en/memoryExplorer";
import { projects } from "./en/projects";
import { redesign } from "./en/redesign";
import { search } from "./en/search";
import { settings } from "./en/settings";
import { shell } from "./en/shell";
import { timeline } from "./en/timeline";

// English is the source language: every other locale is typed against these keys.
export const en = {
  ...common,
  ...shell,
  ...settings,
  ...dashboard,
  ...memoryExplorer,
  ...knowledge,
  ...search,
  ...graph,
  ...timeline,
  ...context,
  ...projects,
  ...activity,
  ...integrations,
  ...redesign,
};

export type MessageKey = keyof typeof en;
