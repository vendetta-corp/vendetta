// What subtitles add to the marks editor: captions and the CC menu over the
// picture, the cue list beside the marks, and the checks Muxscope makes of cue
// marks, run before a send.
import { useEffect, useRef } from "react";
import { cueProblem, cueSendProblem, cueTable } from "../kit/cues";
import { type DraftMark, isVideo, setCueChecks, wireMark } from "../kit/marks";
import type { Blob } from "../kit/models";
import { store } from "../model/store";
import { CaptionMenu, Captions } from "./Captions";
import { CuePanel, CueToggle, wireVideo } from "./CueSheet";
import { editorParts, useMarkEditor } from "./MarkEditor";

/** A box over the editor's picture, in its place and size as they change. */
function OverPicture({ children }: { children: React.ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const own = box.current;
    const picture = own?.parentElement?.querySelector<HTMLElement>(".mark-stage__content");
    if (!own || !picture) return;
    const follow = () => {
      for (const side of ["left", "top", "width", "height"] as const) own.style[side] = picture.style[side];
    };
    follow();
    const watch = new MutationObserver(follow);
    watch.observe(picture, { attributes: true, attributeFilter: ["style"] });
    return () => watch.disconnect();
  }, []);
  return (
    <div ref={box} className="mark-stage__captions">
      {children}
    </div>
  );
}

/** Over the editor's picture: the chosen track's cues at the frame shown, and the CC menu. */
function Stage() {
  const editor = useMarkEditor();
  if (!editor || !isVideo(editor.item.blob)) return null;
  return (
    <>
      <OverPicture>
        <Captions video={editor.item.blob} ms={editor.timeMs} compact />
      </OverPicture>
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
