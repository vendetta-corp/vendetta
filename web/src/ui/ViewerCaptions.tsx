// Captions in the full-screen viewer: the CC menu among its top bar's actions,
// and the chosen track's cues above the video's controls, clear of their shade.
import { isVideo } from "../kit/media";
import { registerViewerExtension, type ViewerApi } from "../model/viewer";
import { CaptionMenu, Captions } from "./Captions";

function Caption({ api }: { api: ViewerApi }) {
  if (!isVideo(api.item.blob)) return null;
  return <Captions video={api.item.blob} ms={Math.round(api.time * 1000)} flow />;
}

function Toolbar({ api }: { api: ViewerApi }) {
  if (!isVideo(api.item.blob)) return null;
  return <CaptionMenu video={api.item.blob} className="viewer__icon" />;
}

registerViewerExtension({ key: "captions", Caption, Toolbar });
