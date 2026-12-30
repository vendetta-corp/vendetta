# Plugin UI: what a click does

A contribution's or node's `on` ([Plugin UI](plugin-ui.md)): the public reference lists the
kinds and routes. Beyond it:

- `{navigate: ROUTE}` also takes `{plugin_page: {plugin, page}}` and `{page_view: {page, preview?}}`.
  - On a node with `chat_key`, `{chat: {}}` opens that conversation: messaging fills the
    topic and drops the click when the chat isn't this person's. A `page_view` there gets
    that chat as `topic`; a plugin's own `topic` is dropped.
  - `page_view` (kit `ui::page_view`) opens a pages-folder page from the chat `topic`, beside
    the chat `page` `open` answers; `preview: true` has no chat and refuses send and save.
    Save as app (kit `ui::save_as_app_draft`, into the composer, never sent) shows unless
    a held page opens this one with `page_view`; it waits for the `apps` plugin's `nav`
    page.
  - `draft` is composer text, never sent by itself; `forward` appends it after any draft
    in the picked chat.
