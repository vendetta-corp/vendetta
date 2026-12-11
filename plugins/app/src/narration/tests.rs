use super::*;

/// The speech plugin's ElevenLabs piece, as its `narrate_piece` declares it.
const CHUNK_CHARS: usize = 4_500;

#[test]
fn speakable_keeps_prose_and_drops_code_tables_quotes_and_tools() {
    let reply = "# Done\n\nI fixed **the bug** in `app.rs`; see [the PR](https://x.dev/1) \
                     or https://x.dev/2\n\n> thinking\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
                     \u{2029}⏺ Bash(ls)\n\n- first\n- second!\n";
    assert_eq!(
        speakable(reply),
        "Done. I fixed the bug in app.rs; see the PR or link. first. second!"
    );
}

/// Hands back what it was asked to read, to show what reached the voice,
/// as if read at this pace.
struct Echo;

const ECHO_PACE: f64 = 0.05;

impl Voice for Echo {
    fn start(&self, _: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
        Ok(Box::new(Echo))
    }
}

impl Reading for Echo {
    fn read(&mut self, piece: &str, _: &AtomicBool) -> Result<Audio> {
        Ok(Audio {
            mime: "text/plain",
            bytes: piece.as_bytes().to_vec(),
            seconds: piece.chars().count() as f64 * ECHO_PACE,
        })
    }
}

/// Echo, reading the first piece until the rewrite has written the rest and
/// closed its output (it then creates `done`), as a voice service takes a while.
struct Slow {
    done: std::path::PathBuf,
}

impl Voice for Slow {
    fn start(&self, _: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
        Ok(Box::new(SlowReading {
            first: true,
            done: &self.done,
        }))
    }
}

struct SlowReading<'a> {
    first: bool,
    done: &'a std::path::Path,
}

impl Reading for SlowReading<'_> {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
        if std::mem::take(&mut self.first) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !self.done.exists() {
                assert!(Instant::now() < deadline, "the rewrite never ended");
                std::thread::sleep(Duration::from_millis(5));
            }
            // sleep-ok: the rewrite's reader thread passes on its end, which nothing here can see
            std::thread::sleep(Duration::from_millis(100));
        }
        Echo.read(piece, stop)
    }
}

/// Each piece read, as text, and how long after the start it came.
fn parts(narrator: &Narrator, text: &str) -> (Vec<(String, Duration)>, Result<()>) {
    let (parts, result) = lengths(narrator, text);
    let parts = parts.into_iter().map(|(text, at, _)| (text, at)).collect();
    (parts, result)
}

/// Each piece read, as text, when it came, and the whole reading's length
/// estimated with it.
fn lengths(narrator: &Narrator, text: &str) -> (Vec<(String, Duration, f64)>, Result<()>) {
    let started = Instant::now();
    let mut parts = Vec::new();
    let result = narrator.narrate(text, &AtomicBool::new(false), &mut |audio, length| {
        parts.push((
            String::from_utf8(audio.bytes.clone()).unwrap(),
            started.elapsed(),
            length,
        ));
        Ok(())
    });
    (parts, result)
}

fn texts(parts: &[(String, Duration)]) -> Vec<&str> {
    parts.iter().map(|(text, _)| text.as_str()).collect()
}

fn rewriter(script: &str, timeout: u64) -> (tempfile::TempDir, Narrator) {
    let directory = tempfile::tempdir().unwrap();
    let command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    let settings = RewriteSettings {
        provider: None,
        model: None,
        effort: default_effort(),
        command: command.clone(),
        timeout_seconds: timeout,
    };
    let rewrite = Rewrite::new(
        &settings,
        Rewriter::Command(command),
        directory.path().join("rewrite"),
    );
    (
        directory,
        Narrator::new(Box::new(Echo), Some(rewrite), CHUNK_CHARS),
    )
}

#[test]
fn replies_are_rewritten_for_listening_in_a_private_folder_never_as_agents() {
    let (directory, narrator) = rewriter(
        "input=$(cat); case \"$input\" in *'Reply:'*'**Done**'*) ;; *) exit 3;; esac; \
             printf '%s' \"$VENDETTA_INTERNAL\" > marker; echo '  Done, spoken.  '",
        10,
    );
    let (parts, result) = parts(&narrator, "**Done**");
    result.unwrap();
    assert_eq!(texts(&parts), ["Done, spoken."]);
    let marker = directory.path().join("rewrite/marker");
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "1");
}

#[test]
fn pieces_are_read_while_the_rewrite_is_still_writing() {
    let first = format!("First {}.", "a".repeat(300));
    let (_directory, narrator) = rewriter(
        &format!("cat >/dev/null; echo '{first}'; sleep 6; echo 'Second. Third.'"),
        10,
    );
    let (parts, result) = parts(&narrator, "Reply.");
    result.unwrap();
    assert_eq!(texts(&parts), [first.as_str(), "Second. Third."]);
    assert!(parts[0].1 < Duration::from_secs(4), "{:?}", parts[0].1);
    assert!(parts[1].1 >= Duration::from_secs(6));
}

#[test]
fn each_part_estimates_the_whole_reading_with_the_pace_learned_before() {
    let narrator = Narrator::new(Box::new(Echo), None, CHUNK_CHARS);
    let text = |word: &str| -> String {
        (0..60)
            .map(|n| format!("Sentence {n} {}. ", word.repeat(88 / word.len())))
            .collect()
    };
    let exact = |parts: &[(String, Duration, f64)]| -> f64 {
        parts
            .iter()
            .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
            .sum()
    };
    let (first, result) = lengths(&narrator, &text("x"));
    result.unwrap();
    let total = exact(&first);
    assert!(first.len() > 2);
    // Even the first part tells about how long the whole reading is.
    assert!(first[0].2 > total * 0.8, "{} of {total}", first[0].2);
    assert!((first.last().unwrap().2 - total).abs() < 1e-9);
    // The next reading starts from the pace this one had.
    let (next, result) = lengths(&narrator, &text("y"));
    result.unwrap();
    let total = exact(&next);
    assert!(
        (next[0].2 / total - 1.0).abs() < 0.05,
        "{} of {total}",
        next[0].2
    );
    // A cached replay knows its length exactly.
    let (replayed, _) = lengths(&narrator, &text("x"));
    let total = exact(&first);
    assert!(
        replayed
            .iter()
            .all(|(_, _, length)| (length - total).abs() < 1e-9)
    );
}

#[test]
fn until_the_rewrite_ends_it_is_expected_to_run_as_long_as_the_prose() {
    let sentences: Vec<String> = (0..30)
        .map(|n| format!("Sentence {n} {}.", "x".repeat(88)))
        .collect();
    let (head, rest) = (sentences[..3].join(" "), sentences[3..].join(" "));
    let (_directory, narrator) = rewriter(
        &format!("cat >/dev/null; echo '{head}'; sleep 6; echo '{rest}'"),
        10,
    );
    *narrator.pace.lock().unwrap() = ECHO_PACE;
    let (parts, result) = lengths(&narrator, &sentences.join("\n\n"));
    result.unwrap();
    let total: f64 = parts
        .iter()
        .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
        .sum();
    assert!(
        parts[0].1 < Duration::from_secs(4),
        "read before the rewrite ended"
    );
    assert!(
        (parts[0].2 / total - 1.0).abs() < 0.1,
        "{} of {total}",
        parts[0].2
    );
    assert!((parts.last().unwrap().2 - total).abs() < 1e-9);
}

#[test]
fn what_the_rewrite_wrote_while_a_piece_was_read_counts_toward_its_estimate() {
    let sentences: Vec<String> = (0..30)
        .map(|n| format!("Sentence {n} {}.", "x".repeat(88)))
        .collect();
    let (head, rest) = (sentences[0].clone(), sentences[1..].join(" "));
    let marks = tempfile::tempdir().unwrap();
    let done = marks.path().join("done");
    let (_directory, mut narrator) = rewriter(
        &format!(
            "cat >/dev/null; echo '{head}'; sleep 0.1; echo '{rest}'; exec >&-; : > '{}'",
            done.display()
        ),
        10,
    );
    narrator.voice = Box::new(Slow { done });
    *narrator.pace.lock().unwrap() = ECHO_PACE;
    // Far shorter than the rewrite, so an estimate from it would be wrong.
    let (parts, result) = lengths(&narrator, "Reply.");
    result.unwrap();
    let total: f64 = parts
        .iter()
        .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
        .sum();
    assert!(parts.len() > 2);
    assert!(
        (parts[0].2 - total).abs() < 1e-6,
        "{} of {total}",
        parts[0].2
    );
}

#[test]
fn a_failed_or_slow_rewrite_reads_the_reply_prose_unless_some_was_read() {
    let reply = "# As is\n\n```\ncode\n```\n";
    let (_failed, failing) = rewriter("cat >/dev/null; exit 1", 10);
    let (read, result) = parts(&failing, reply);
    result.unwrap();
    assert_eq!(texts(&read), ["As is."]);
    let (_empty, empty) = rewriter("cat >/dev/null; echo '  '", 10);
    assert_eq!(texts(&parts(&empty, reply).0), ["As is."]);
    let (_slow, mut slow) = rewriter("sleep 30", 5);
    slow.rewrite.as_mut().unwrap().timeout = Duration::from_millis(200);
    let started = Instant::now();
    assert_eq!(texts(&parts(&slow, reply).0), ["As is."]);
    assert!(started.elapsed() < Duration::from_secs(10));
    // Once a piece was heard, starting over would repeat it.
    let first = format!("First {}.", "a".repeat(300));
    let (_partway, partway) = rewriter(
        &format!("cat >/dev/null; echo '{first}'; sleep 1; exit 1"),
        10,
    );
    let (read, result) = parts(&partway, reply);
    assert_eq!(texts(&read), [first.as_str()]);
    assert!(result.unwrap_err().to_string().contains("partway"));
}

#[test]
fn readings_are_cached_by_reply() {
    let (_directory, narrator) = rewriter("cat >/dev/null; date +%s%N", 10);
    let first = parts(&narrator, "Reply.").0;
    assert_eq!(parts(&narrator, "Reply.").0[0].0, first[0].0);
    assert_ne!(parts(&narrator, "Another.").0[0].0, first[0].0);
}

#[test]
fn the_first_piece_is_short_and_later_ones_grow() {
    let sentence = |n: usize| format!("Sentence {n} {}. ", "x".repeat(88));
    let text: String = (0..80).map(sentence).collect();
    let mut pieces = Pieces::new(CHUNK_CHARS);
    let mut all = Vec::new();
    // Written a few characters at a time, as a model streams it.
    for chunk in text.as_bytes().chunks(7) {
        all.extend(pieces.push(std::str::from_utf8(chunk).unwrap()));
    }
    all.extend(pieces.finish());
    let lengths: Vec<usize> = all.iter().map(|piece| piece.chars().count()).collect();
    assert!((100..250).contains(&lengths[0]), "{lengths:?}");
    assert!((400..520).contains(&lengths[1]), "{lengths:?}");
    assert!(lengths.iter().all(|length| *length <= CHUNK_CHARS));
    assert_eq!(all.join(" "), text.trim());
    assert!(all.iter().all(|piece| piece.ends_with('.')));
}

#[test]
fn sentences_end_at_marks_followed_by_space_and_overlong_ones_split_at_words() {
    assert_eq!(sentence_end("Version 1.1 is out. Next"), Some(19));
    assert_eq!(sentence_end("He said \"done.\" Then"), Some(15));
    assert_eq!(sentence_end("Line\nnext"), Some(5));
    assert_eq!(sentence_end("Not yet."), None, "more may follow");
    let mut pieces = Pieces::new(CHUNK_CHARS);
    let long = "word ".repeat(1_000);
    let mut all = pieces.push(&long);
    all.extend(pieces.finish());
    assert!(all.len() == 2 && all.iter().all(|piece| piece.len() <= CHUNK_CHARS));
    assert!(Pieces::new(CHUNK_CHARS).finish().is_empty());
}

#[test]
fn links_become_words_before_the_rewrite() {
    assert_eq!(
        without_links("Ready: https://x.dev/a?b=1. See [log](http://y/z) and <https://q>"),
        "Ready: a link. See [log](a link) and <a link>"
    );
    assert_eq!(without_links("no links"), "no links");
}

#[test]
fn a_closed_listener_ends_the_reading() {
    let narrator = Narrator::new(Box::new(Echo), None, CHUNK_CHARS);
    let text: String = (0..60).map(|n| format!("Sentence {n}. ")).collect();
    let mut heard = 0;
    let error = narrator
        .narrate(&text, &AtomicBool::new(false), &mut |_, _| {
            heard += 1;
            bail!("The app left")
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "The app left");
    assert_eq!(heard, 1);
}

#[test]
fn pieces_stay_within_what_the_voice_declares() {
    let mut pieces = Pieces::new(300);
    let text = "A sentence of some length that keeps going. ".repeat(40);
    let mut all = pieces.push(&text);
    all.extend(pieces.finish());
    assert!(all.len() > 4, "{all:?}");
    assert!(
        all.iter().all(|piece| piece.chars().count() <= 300),
        "{all:?}"
    );
}

#[test]
fn the_rewrite_is_the_harness_named_or_the_default_one_that_completes() {
    let harnesses: vendetta_protocol::Harnesses = serde_json::from_value(serde_json::json!([
        {"id": "writer", "name": "Writer", "icon": {"glyph": "W", "fallback": "Writer", "color": "#000000"},
         "capabilities": ["launch", "completes"]},
        {"id": "watcher", "name": "Watcher", "icon": {"glyph": "V", "fallback": "Watcher", "color": "#000000"},
         "capabilities": []},
    ]))
    .unwrap();
    let settings = |provider: Option<&str>| RewriteSettings {
        provider: provider.map(str::to_owned),
        model: None,
        effort: default_effort(),
        command: Vec::new(),
        timeout_seconds: 30,
    };
    assert_eq!(
        choose(&settings(Some("writer")), "watcher", &harnesses),
        Ok("writer".into())
    );
    assert_eq!(
        choose(&settings(None), "writer", &harnesses),
        Ok("writer".into())
    );
    // One that answers no prompt headless, by name or as the default.
    assert_eq!(
        choose(&settings(Some("watcher")), "writer", &harnesses),
        Err("Watcher answers no rewrite".into())
    );
    assert!(choose(&settings(None), "watcher", &harnesses).is_err());
    // An id the worker does not know, or no default at all.
    assert_eq!(
        choose(&settings(Some("nobody")), "writer", &harnesses),
        Err("nobody is no harness the worker knows".into())
    );
    assert!(choose(&settings(None), "", &harnesses).is_err());
    // No worker to ask: replies are read as they are.
    let nowhere = std::path::Path::new("/nonexistent/vendetta-control.sock");
    assert!(super::rewriter(nowhere, &settings(Some("writer"))).is_none());
    let mut command = settings(None);
    command.command = vec!["rewrite".into()];
    assert!(matches!(
        super::rewriter(nowhere, &command),
        Some(Rewriter::Command(_))
    ));
}
