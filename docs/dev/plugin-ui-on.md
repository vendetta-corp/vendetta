# Plugin UI: what a click does

A contribution's or node's `on` ([Plugin UI](plugin-ui.md)) is one of:

- `{page: ID}` opens one of the plugin's pages.
- `{navigate: ROUTE}` opens an app page, ROUTE one of `{chat: {topic}}`,
  `{terminal: {topic}}`, `{new_agent: {project?, draft?}}`, `{forward: {draft}}`,
  `{schedules: {}}`, `{schedule: {id}}`, `{tasks: {}}`, `{task: {id}}`,
  `{project: {name, person?}}`, `{settings: {}}`, `{home: {}}`, `{plugin_page: {plugin, page}}` (another plugin's page, as its `nav` entry opens it), `{page_view: {page,
  preview?}}`. An unknown route skips the node. On a node naming a conversation as
  `chat_key`, `{chat: {}}` (its own `on` or its actions') opens that conversation's chat:
  messaging fills in its topic, and leaves the click out while the chat is not this
  person's; a `page_view` on such a node gets the chat as `topic` (a plugin's own is
  dropped), the page's chat when it was never sent in one, as an app in use. `page_view` opens a pages-folder page by name (the kit's `ui::page_view`
  reads it) in the app's page viewer with the chat messaging's page `open` names, else its `topic`: beside
  the page on a wide window, a sheet under it on a narrow one, with Open chat;
  `preview: true` runs it with sending and saving off and no chat. The viewer of a page
  with a chat offers Save as app (the kit's `ui::save_as_app_draft` in that chat's
  composer, never sent) unless a page the app holds opens it with `page_view`, as the
  Apps page's In use rows do; the viewer reads the `apps` plugin's `nav` page while it
  shows, and draws no button until that page has come. `draft` is text put in the composer, never sent by itself: New agent's
  first message (`new_agent`), or, for `forward`, the chat the owner picks from the
  app's own list of live agents, after any draft already there.
- `{action: NAME}` calls the plugin with the arguments it published ([data flow](plugin-ui-flow.md#data-flow)). The
  reply may carry a `notice` text to show and an `on` (navigate or page) to follow.
- `{filter: {FACET: [VALUES]}}` (pages only) sets those facets of the page's filter.
- `{url: "https://…"}` opens an https page outside the app ([links](plugin-ui-diffs.md#links)).
- `{copy: TEXT}` puts TEXT (up to 4 KiB) on the device's clipboard and says "Copied".
