import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { startFrameProbe } from "./perf";
import "./styles.css";
import "./ui-system.css";

// Inert until started from the developer console; used for reproducible
// frame-time measurements instead of guessing from screenshots.
window.__khemnoraPerf = { start: startFrameProbe };

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
