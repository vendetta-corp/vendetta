# Upstreaming the two patches (#95)

Checked 2026-12-04: crates.io's newest crossterm is still 0.29.0 (2025-04-05), and
neither fix is on master. Upstream already has open work on both, so three texts
are below, none sent yet:

1. modifyOtherKeys (`CSI 27 ; mod ; code ~`): two open PRs do what our patch
   does, crossterm-rs/crossterm#1182 (fixes issue #1180) and #1178. #1182 routes
   the sequence through the `CSI u` parser, so Shift+Tab reads as BackTab, and
   it covers our cases (Shift+Enter, Alt+Enter, Ctrl+J, Shift+Tab). A third PR
   would only add noise, so this one is a comment backing #1182.
2. ESC ESC: open PR #1143 makes `ESC ESC` read as Alt+Esc. Today it reads as one
   Esc that drops the second key, and with #1143 a quick Esc Esc would read as
   Alt+Esc. Either way an app that counts two Escs (leave the box, then leave
   the chat) misses the second. First, a comment on #1143 that raises this.
   Then, if maintainers want the two-Esc reading, the PR below.

Once a release has both, remove `third_party/crossterm`, the `[patch.crates-io]`
entry and its `exclude`, and the `third_party/**` exemption in
`.githooks/pre-commit`. Keep `ui::event_loop::tests::two_escapes_in_one_read_are_two_escapes`.

## 1. Comment on #1182

> We have shipped the same fix as a vendored patch for a few weeks: tmux with
> `extended-keys-format xterm` sends Shift+Enter, Alt+Enter and Ctrl+J as
> `CSI 27;2;13~`, `CSI 27;3;13~` and `CSI 27;5;106~`, and 0.29 drops all three.
> Reusing the `CSI u` mapping, as this PR does, gives what we expect for those and
> for `CSI 27;2;9~` (BackTab). We'd be glad to drop our patch once this is
> released. Thanks!

## 2a. Comment on #1143

> One case to weigh before ESC ESC becomes Alt+Esc: two quick Esc presses often
> arrive in one read, especially over SSH or through tmux, and are then the same
> bytes as Alt+Esc. An app where each Esc backs out one level (close a field,
> then the view) gets one key today, as 0.29 drops the second ESC, and would get
> Alt+Esc with this change. Neither reading gives it two Escs. Without
> keyboard-enhancement flags the two can't be told apart, so which reading
> should crossterm pick? We patch the parser to yield Esc, Esc (diff below) and
> could open it as a PR if that fits better, or as an opt-in.

## 2b. PR: "Parse ESC ESC in one read as two Esc keys"

Use this only if maintainers prefer two Escs over #1143's Alt+Esc.

**Description**

> On Unix, when `ESC ESC` arrives in one read, `parse_event` returns a single
> Esc for both bytes and the parser clears its buffer, so the second key is lost.
> This happens with two quick Esc presses, often over SSH or tmux.
>
> `Parser::advance` (in both `mio.rs` and `tty.rs`) now keeps the second ESC
> after emitting the first Esc. It then parses that ESC again: alone, it is a
> second Esc; with more input, it starts the next sequence (`ESC ESC [ A` is
> Esc, then Up).
>
> Tests: `two_escapes_in_one_read_are_two_escapes` and
> `escape_then_sequence_in_one_read`, in `mio.rs`.

**Diff** (against master; `tty.rs` gets the same `advance` change)

```diff
--- a/src/event/source/unix/mio.rs
+++ b/src/event/source/unix/mio.rs
@@ fn advance(&mut self, buffer: &[u8], more: bool) {
             match parse_event(&self.buffer, more) {
                 Ok(Some(ie)) => {
                     self.internal_events.push_back(ie);
+                    // ESC ESC in one read: the first is an Esc, and the second
+                    // an Esc too or the start of what follows.
+                    let again = self.buffer == [b'\x1B', b'\x1B'];
                     self.buffer.clear();
+                    if again {
+                        self.buffer.push(b'\x1B');
+                        if let Ok(Some(ie)) = parse_event(&self.buffer, more) {
+                            self.internal_events.push_back(ie);
+                            self.buffer.clear();
+                        }
+                    }
                 }
@@ impl Iterator for Parser {
+
+#[cfg(test)]
+mod tests {
+    use super::*;
+    use crate::event::{Event, KeyCode};
+
+    fn keys(parser: &mut Parser) -> Vec<KeyCode> {
+        parser
+            .filter_map(|event| match event {
+                InternalEvent::Event(Event::Key(key)) => Some(key.code),
+                _ => None,
+            })
+            .collect()
+    }
+
+    #[test]
+    fn two_escapes_in_one_read_are_two_escapes() {
+        let mut parser = Parser::default();
+        parser.advance(b"\x1B\x1B", false);
+        assert_eq!(keys(&mut parser), [KeyCode::Esc, KeyCode::Esc]);
+    }
+
+    #[test]
+    fn escape_then_sequence_in_one_read() {
+        let mut parser = Parser::default();
+        parser.advance(b"\x1B\x1B[A", false);
+        assert_eq!(keys(&mut parser), [KeyCode::Esc, KeyCode::Up]);
+    }
+}
```

Before sending: apply it to a crossterm master checkout, run
`cargo test --all-features` there, and check the `ESC ESC [ A` case, since
`parse_event` reads `ESC [` after the first byte differently from a lone ESC.
