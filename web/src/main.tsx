// A browser fetches only the files of the scripts a page shows. Code's Latin comes last: of two files that name
// no script, the last is the font's own, whose 0 is the width of a column (`ch`).
import "@fontsource-variable/inter/opsz.css";
import "@fontsource/jetbrains-mono/cyrillic-400.css";
import "@fontsource/jetbrains-mono/cyrillic-600.css";
import "@fontsource/jetbrains-mono/latin-400.css";
import "@fontsource/jetbrains-mono/latin-600.css";
import "./styles/app.css";
import "./styles/push.css";
import "./styles/media.css";
import "./styles/home.css";
import "./styles/marks.css";
import "./styles/photo-editor.css";
import "./styles/sharing.css";
import "./styles/group.css";
import "./styles/quiet.css";
import "./styles/phone.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { keepCopy, narrow } from "./model/hosts";
import { reach } from "./model/servers";
import { Recover } from "./ui/Recover";
import { trackVisualViewport } from "./ui/viewport";
// Subtitles in the marks editor: captions, the cue list, and the cue checks.
import "./ui/EditorCues";

const servers = reach();
if (servers) narrow(servers);
keepCopy();
trackVisualViewport();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Recover part="app">
      <App />
    </Recover>
  </StrictMode>,
);
