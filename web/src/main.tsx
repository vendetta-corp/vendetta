// Latin, Latin Extended, and Cyrillic cover the languages agents answer in; the
// build inlines them so the page loads in a handful of requests.
import "@fontsource/geist/latin-400.css";
import "@fontsource/geist/latin-ext-400.css";
import "@fontsource/geist/cyrillic-400.css";
import "@fontsource/geist/latin-500.css";
import "@fontsource/geist/latin-ext-500.css";
import "@fontsource/geist/cyrillic-500.css";
import "@fontsource/geist/latin-600.css";
import "@fontsource/geist/latin-ext-600.css";
import "@fontsource/geist/cyrillic-600.css";
import "@fontsource/geist-mono/latin-400.css";
import "@fontsource/geist-mono/cyrillic-400.css";
import "@fontsource/instrument-serif/latin-400.css";
import "./styles/app.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
