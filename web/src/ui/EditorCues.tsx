// What subtitles add to the marks editor: captions and the CC menu over the
// picture, the cue list beside the marks, and the checks Muxscope makes of cue
// marks, run before a send.
import { cueProblem, cueSendProblem, cueTable } from "../kit/cues";
import { type DraftMark, isVideo, setCueChecks, wireMark } from "../kit/marks";
import type { Blob } from "../kit/models";
import { store } from "../model/store";
import { CaptionMenu, Captions } from "./Captions";
import { CuePanel, CueToggle, wireVideo } from "./CueSheet";
import { editorParts, useMarkEditor } from "./MarkEditor";

/** Over the editor's picture: the chosen track's cues at the frame shown, and the CC menu. */
function Stage() {
  const editor = useMarkEditor();
  if (!editor || !isVideo(editor.item.blob)) return null;
  return (
    <>
      <Captions video={editor.item.blob} ms={editor.timeMs} compact />
      <span className="mark-stage__cc" onPointerDown={(e) => e.stopPropagation()}>
        <CaptionMenu video={editor.item.blob} className="video-tile__button" />
      </span>
    </>
  );
}

editorParts.stage = Stage;
editorParts.panel = CuePanel;
editorParts.tools = CueToggle;

/** The tracks' cues as loaded so far, for the reply's media. */
const loaded = (media: Blob[]) => cueTable(media.map(wireVideo), store.subtitles.cues);

setCueChecks({
  mark(mark: DraftMark, cue, blob) {
    return cueProblem(wireMark(mark), wireVideo(blob), store.subtitles.cues[cue.track], !!mark.voice);
  },
  all(marks, media) {
    return cueSendProblem(marks.map(wireMark), media.map(wireVideo), loaded(media));
  },
});
