// The owner's marks on plugin pages as their message shows them: a compact
// numbered list of what each marks and its note, and a link to each page.
import type { Message } from "../kit/models";
import { routePath } from "../model/store";

export function PageMarksReply({ message }: { message: Message }) {
  const marks = message.pageMarks ?? [];
  const pages = [...new Map(marks.map((m) => [`${m.plugin}/${m.page}`, m])).values()];
  return (
    <div className="marked is-page" role="group" aria-label="Page marks">
      <ol className="marked__notes">
        {marks.map((mark) => (
          <li key={mark.number} className="marked__note" data-testid={`page-mark-note-${mark.number}`}>
            <span className="mark-badge" aria-label={`Mark ${mark.number}`}>
              {mark.number}
            </span>
            <div className="marked__body">
              <span className="marked__where">
                <span className="marked__item">{mark.item}</span>
                {mark.where && <span className="num"> · {mark.where}</span>}
              </span>
              <p className="marked__text">{mark.note}</p>
            </div>
          </li>
        ))}
      </ol>
      {pages.map((m) => (
        <a key={`${m.plugin}/${m.page}`} className="marked__media" href={`#/${routePath({ kind: "plugin", plugin: m.plugin, page: m.page })}`}>
          Open the page
        </a>
      ))}
    </div>
  );
}
