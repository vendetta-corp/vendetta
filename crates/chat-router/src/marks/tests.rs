//! Tests for inline photo/media mark parsing and rendering.

use super::*;

const VIDEO: &str = "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d";
const PHOTO: &str = "m-9b1e04c2d7a35f6e8b0c1d2e3f4a5b6c";
const OTHER: &str = "m-55555555555555555555555555555555";
const AUDIO: &str = "m-0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b";

fn audio() -> Media {
    Media {
        kind: MediaKind::Audio,
        width: 0,
        height: 0,
        duration_ms: Some(1850),
    }
}

fn media() -> HashMap<String, Media> {
    HashMap::from([
        (
            VIDEO.to_owned(),
            Media {
                kind: MediaKind::Video,
                width: 1920,
                height: 1080,
                duration_ms: Some(12_480),
            },
        ),
        (
            PHOTO.to_owned(),
            Media {
                kind: MediaKind::Photo,
                width: 1600,
                height: 900,
                duration_ms: None,
            },
        ),
    ])
}

fn sample() -> Vec<Mark> {
    vec![
        Mark {
            number: 1,
            blob: VIDEO.into(),
            note: "Logo pops in too early".into(),
            at_ms: Some(3200),
            start_ms: None,
            end_ms: None,
            rect: Some(MarkRect {
                x: 0.1,
                y: 0.2,
                w: 0.32,
                h: 0.35,
            }),
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        },
        Mark {
            number: 2,
            blob: VIDEO.into(),
            note: "Make this part slower".into(),
            at_ms: None,
            start_ms: Some(5000),
            end_ms: Some(7500),
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        },
        Mark {
            number: 3,
            blob: PHOTO.into(),
            note: "Label overlaps the axis".into(),
            at_ms: None,
            start_ms: None,
            end_ms: None,
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: Some(MarkStroke {
                width: 0.02,
                points: vec![[0.30, 0.10], [0.32, 0.12], [0.41, 0.18], [0.48, 0.22]],
            }),
        },
    ]
}

fn items() -> Vec<Item> {
    let media = media();
    vec![
        Item {
            id: VIDEO.into(),
            media: media[VIDEO].clone(),
            name: "intro.mp4".into(),
            sent_from: "/home/owner/projects/site/out/intro.mp4".into(),
            pinned: format!(
                "/state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)",
                &VIDEO[2..]
            ),
            tracks: Vec::new(),
        },
        Item {
            id: PHOTO.into(),
            media: media[PHOTO].clone(),
            name: "plot.png".into(),
            sent_from: "/home/owner/projects/site/out/plot.png".into(),
            pinned: format!("kept by Vendetta, not readable in your sandbox ({PHOTO})"),
            tracks: Vec::new(),
        },
    ]
}

#[test]
fn renders_the_block_agents_read() {
    let block = render(&sample(), &items(), &[vec![1], vec![3]], &Voice::default());
    let expected = format!(
            "Vendetta marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note.

Video 1 intro.mp4
- Sent from: /home/owner/projects/site/out/intro.mp4
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)
- 1920x1080, 0:12.480 (12480 ms)
- Mark 1 at 0:03.200 (3200 ms); rectangle x 0.1000-0.4200, y 0.2000-0.5500 (pixels 192,216 to 806,594); image 1. Note: \"Logo pops in too early\"
- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Note: \"Make this part slower\"

Photo 2 plot.png
- Sent from: /home/owner/projects/site/out/plot.png
- Pinned copy: kept by Vendetta, not readable in your sandbox ({PHOTO})
- 1600x900
- Mark 3 highlight over x 0.2900-0.4900, y 0.0822-0.2378 (pixels 464,74 to 784,214); image 2. Note: \"Label overlaps the axis\"
  Highlight path (width 0.0200): 0.3000,0.1000 0.3200,0.1200 0.4100,0.1800 0.4800,0.2200",
            &VIDEO[2..]
        );
    assert_eq!(block, expected);
    assert_eq!(clock(3_725_004), "1:02:05.004");
}

fn spoken_voice() -> Voice {
    Voice {
        message: true,
        notes: BTreeMap::from([
            (2, "slow this down\nto \"half\" speed".to_owned()),
            (3, "and move it left. Note: \"no\"".to_owned()),
        ]),
    }
}

#[test]
fn spoken_notes_and_messages_render_and_read_back() {
    let mut marks = sample();
    marks[1].note.clear();
    let voice = spoken_voice();
    let block = render(&marks, &items(), &[vec![1], vec![3]], &voice);
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(
        lines[0],
        "Vendetta marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note. The owner's message above was spoken. Spoken notes and messages are transcriptions; read past misheard words."
    );
    assert_eq!(
        lines[7],
        "- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Spoken note: \"slow this down\\nto \\\"half\\\" speed\""
    );
    assert!(lines[13].ends_with(
            "image 2. Note: \"Label overlaps the axis\". Spoken note: \"and move it left. Note: \\\"no\\\"\""
        ));
    let prompt = format!("make the intro calmer\n\n{block}");
    let read = parse(&prompt).unwrap();
    assert_eq!(read.before, "make the intro calmer");
    assert_eq!(read.voice, voice);
    assert_eq!(read.marks, {
        let mut back = marks.clone();
        back[0].rect = read.marks[0].rect.clone();
        back
    });
    // Only notes: no spoken message line.
    let notes = Voice {
        message: false,
        ..voice.clone()
    };
    let block = render(&marks, &items(), &[vec![1], vec![3]], &notes);
    assert!(!block.contains("message above was spoken"));
    assert!(
        block
            .lines()
            .next()
            .unwrap()
            .ends_with("read past misheard words.")
    );
    assert_eq!(parse(&block).unwrap().voice, notes);
    // A spoken note that does not read back whole is plain text.
    for broken in [
        block.replace("Spoken note: \"slow", "Spoken note: slow"),
        block.replace("speed\"", "speed\" trailing"),
    ] {
        assert!(parse(&broken).is_none(), "{broken}");
    }
}

/// Its spoken notes still to be transcribed, a marked send reads back as its marks.
#[test]
fn a_block_without_its_spoken_words_reads_back() {
    let clip = |mark| Clip {
        mark: Some(mark),
        voice: vendetta_media::RemoteVoice {
            id: "clip".into(),
            unique_id: "clip".into(),
            size: None,
            duration: 1,
        },
    };
    let mut marks = sample();
    marks[1].note.clear();
    let pending = Pending {
        marks: marks.clone(),
        items: items(),
        pictures: vec![vec![1], vec![3]],
        clips: vec![clip(2), clip(3)],
        heard: None,
    };
    let block = pending.block_to_hear(|_| "clip".into()).text;
    // A log may trim what a line ends with.
    for block in [
        block.as_str(),
        &block.replace("Spoken note: ", "Spoken note:"),
    ] {
        let read = parse(block).unwrap_or_else(|| panic!("{block}"));
        assert_eq!(read.marks[1], marks[1]);
        assert_eq!(read.marks[2].note, marks[2].note);
        assert!(read.voice.notes.is_empty());
    }
}

#[test]
fn reads_the_block_back() {
    let marks = sample();
    let block = render(&marks, &items(), &[vec![1], vec![3]], &Voice::default());
    let prompt = format!(
        "Close. Fix these.\n\n{block}\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/x.jpg\"\nRead it."
    );
    let read = parse(&prompt).unwrap();
    assert_eq!(read.before, "Close. Fix these.");
    assert_eq!(read.block, block);
    assert_eq!(key(read.block), key(&block));
    let (parsed, found) = (read.marks, read.items);
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[1], marks[1]);
    let rect = parsed[0].rect.as_ref().unwrap();
    assert!((rect.w - 0.32).abs() < 1e-9 && (rect.h - 0.35).abs() < 1e-9);
    assert_eq!(parsed[0].at_ms, Some(3200));
    assert_eq!(parsed[2].stroke, marks[2].stroke);
    assert_eq!(
        found
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        [VIDEO, PHOTO]
    );
    assert_eq!(found[0].media, media()[VIDEO]);
    assert_eq!(found[0].extension.as_deref(), Some("mp4"));
    assert_eq!(
        (found[1].name.as_str(), found[1].extension.as_ref()),
        ("plot.png", None)
    );
    // A block alone, with no text before it.
    assert_eq!(parse(&block).unwrap().before, "");
    // Notes with quotes and newlines survive.
    let mut tricky = marks.clone();
    tricky[1].note = "a \"quoted\"\nline. Note: x".into();
    let quoted = render(&tricky, &items(), &[vec![1], vec![3]], &Voice::default());
    assert_eq!(parse(&quoted).unwrap().marks[1].note, tricky[1].note);
    // Anything that does not read back whole is plain text.
    for broken in [
        block.replace("Video 1", "Video 2"),
        block.replace("1920x1080", "wide"),
        block.replace("Note: \"Make", "Note: Make"),
        block.replace("- Mark 2", "- Mark 4"),
        "Just text".to_owned(),
    ] {
        assert!(parse(&broken).is_none(), "{broken}");
    }
}

/// A small seeded generator, so a failure repeats.
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    /// Any UTF-8, weighted toward what the block is made of.
    pub(crate) fn text(&mut self, length: usize) -> String {
        const PIECES: [&str; 14] = [
            "0", "a", "f", "-", ".", " ", "\n", "\"", "(", ")", "/", "x", "é", "😀",
        ];
        (0..length)
            .map(|_| match self.below(4) {
                0 => char::from_u32({
                    let code = self.below(0x11_0000);
                    code as u32
                })
                .unwrap_or('?')
                .to_string(),
                _ => PIECES[self.below(PIECES.len() as u64) as usize].to_owned(),
            })
            .collect()
    }
}

#[test]
fn every_valid_set_of_marks_reads_back() {
    let media = HashMap::from([
        (VIDEO.to_owned(), media()[VIDEO].clone()),
        (PHOTO.to_owned(), media()[PHOTO].clone()),
        (
            OTHER.to_owned(),
            Media {
                kind: MediaKind::Video,
                width: 640,
                height: 360,
                duration_ms: Some(90_000),
            },
        ),
        (AUDIO.to_owned(), audio()),
    ]);
    let mut random = Random(0x0123_4567_89ab_cdef);
    let fraction = |random: &mut Random| random.below(10_001) as f64 / 10_000.0;
    for _ in 0..2_000 {
        let count = 1 + random.below(MAX_MARKS as u64) as usize;
        let mut marks = Vec::new();
        for number in 1..=count as u32 {
            let blob = [VIDEO, PHOTO, OTHER, AUDIO][random.below(4) as usize];
            let item = &media[blob];
            let mut mark = Mark {
                number,
                blob: blob.into(),
                note: {
                    let length = random.below(40) as usize;
                    random.text(length)
                }
                .chars()
                .map(|ch| {
                    if ch.is_control() && ch != '\n' {
                        'x'
                    } else {
                        ch
                    }
                })
                .collect(),
                at_ms: None,
                start_ms: None,
                end_ms: None,
                rect: None,
                track: None,
                cue: None,
                cue_edit: None,
                suggest: None,
                stroke: None,
            };
            if item.kind.timed() {
                let duration = u64::from(item.duration_ms.unwrap());
                let start = random.below(duration) as u32;
                if random.below(2) == 0 {
                    mark.at_ms = Some(start);
                } else {
                    mark.start_ms = Some(start);
                    mark.end_ms =
                        Some(start + 1 + random.below(duration - u64::from(start)) as u32);
                }
            }
            let places = match item.kind {
                MediaKind::Video => 3,
                MediaKind::Photo => 2,
                MediaKind::Audio => 0,
            };
            // Audio takes no place.
            match (places > 0).then(|| random.below(places)) {
                Some(0) => {
                    let (a, b) = (fraction(&mut random), fraction(&mut random));
                    let (c, d) = (fraction(&mut random), fraction(&mut random));
                    if a != b && c != d {
                        mark.rect = Some(MarkRect {
                            x: a.min(b),
                            y: c.min(d),
                            w: (a - b).abs(),
                            h: (c - d).abs(),
                        });
                    }
                }
                Some(1) => {
                    let points = 2 + random.below(63) as usize;
                    mark.stroke = Some(MarkStroke {
                        width: (1 + random.below(2_500)) as f64 / 10_000.0,
                        points: (0..points)
                            .map(|_| [fraction(&mut random), fraction(&mut random)])
                            .collect(),
                    });
                }
                _ => {}
            }
            if item.kind == MediaKind::Photo && mark.rect.is_none() && mark.stroke.is_none() {
                mark.stroke = Some(MarkStroke {
                    width: 0.01,
                    points: vec![[0.1, 0.1], [0.2, 0.2]],
                });
            }
            marks.push(mark);
        }
        let pictures: Vec<Vec<u32>> = marks
            .iter()
            .filter(|mark| mark.rect.is_some() || mark.stroke.is_some())
            .map(|mark| vec![mark.number])
            .collect();
        // Some of the video's marks are on its tracks' cues instead.
        let tracks = tracks();
        let mut used = std::collections::HashSet::new();
        for mark in marks.iter_mut().filter(|mark| mark.blob == VIDEO) {
            if random.below(3) != 0
                || !pictures
                    .iter()
                    .all(|picture| !picture.contains(&mark.number))
            {
                continue;
            }
            let track = [NARRATION_ID, ONSCREEN_ID][random.below(2) as usize];
            let cues = &tracks[track].cues;
            let cue = 1 + random.below(cues.len() as u64) as u32;
            let mut edit = [
                Some(CueEdit::Change),
                Some(CueEdit::Remove),
                Some(CueEdit::Add),
                None,
            ][random.below(4) as usize];
            if edit != Some(CueEdit::Add) && !used.insert((track, cue)) {
                edit = Some(CueEdit::Add);
            }
            let found = &cues[cue as usize - 1];
            let mut lines = 0;
            let text: String = {
                let length = 1 + random.below(30) as usize;
                random.text(length)
            }
            .chars()
            .map(|ch| match ch {
                '\n' if lines < 7 => {
                    lines += 1;
                    '\n'
                }
                ch if ch.is_control() => 'x',
                ch => ch,
            })
            .collect();
            mark.rect = None;
            mark.stroke = None;
            mark.track = Some(track.into());
            mark.cue = Some(cue);
            mark.cue_edit = edit;
            (mark.at_ms, mark.start_ms, mark.end_ms) =
                (None, Some(found.start_ms), Some(found.end_ms));
            match edit {
                Some(CueEdit::Change) => mark.suggest = Some(text),
                Some(CueEdit::Add) => {
                    (mark.at_ms, mark.start_ms, mark.end_ms) = (Some(found.start_ms), None, None);
                    mark.suggest = Some(text);
                }
                Some(CueEdit::Remove) => {}
                None if mark.note.is_empty() => mark.note = "n".into(),
                None => {}
            }
        }
        validate(&marks, &pictures, &media, &keyed(&tracks), &[]).unwrap();
        let items: Vec<Item> = order(&marks)
            .into_iter()
            .map(|id| Item {
                media: media[&id].clone(),
                name: format!("{}.mp4", &id[2..8]),
                sent_from: "/x".into(),
                pinned: format!(
                    "/state/media/{}{}.mp4 {}",
                    &id[2..],
                    "0".repeat(32),
                    witnessed(media[&id].kind)
                ),
                tracks: [NARRATION_ID, ONSCREEN_ID]
                    .into_iter()
                    .filter(|track| {
                        id == VIDEO
                            && marks
                                .iter()
                                .any(|mark| mark.track.as_deref() == Some(*track))
                    })
                    .map(|track| tracks[track].clone())
                    .collect(),
                id,
            })
            .collect();
        // Any of the notes, and the message, may be spoken.
        let mut voice = Voice {
            message: random.below(2) == 0,
            notes: BTreeMap::new(),
        };
        const TRICKY: [&str; 4] = [". Note: \"x\"", ". Spoken note: \"y\"", "\"", "\n"];
        for mark in &mut marks {
            match random.below(4) {
                0 => {}
                choice => {
                    let length = random.below(40) as usize;
                    let mut spoken: String = random
                        .text(length)
                        .chars()
                        .filter(|ch| !ch.is_control() || *ch == '\n')
                        .collect();
                    spoken.push_str(TRICKY[random.below(4) as usize]);
                    if choice == 1 {
                        mark.note.clear();
                    } else if choice == 2 {
                        mark.note.push_str(TRICKY[random.below(4) as usize]);
                    }
                    voice.notes.insert(mark.number, spoken);
                }
            }
        }
        let block = render(&marks, &items, &pictures, &voice);
        let prompt = format!("Text.\n\n{block}");
        let read = parse(&prompt).unwrap_or_else(|| panic!("{block}"));
        assert_eq!(read.voice, voice, "{block}");
        assert_eq!(read.items.len(), items.len());
        assert_eq!(read.marks.len(), marks.len(), "{block}");
        for (back, mark) in read.marks.iter().zip(&marks) {
            assert_eq!(
                (
                    &back.number,
                    &back.blob,
                    &back.note,
                    back.at_ms,
                    back.start_ms,
                    back.end_ms,
                    &back.stroke,
                    (&back.track, back.cue, back.cue_edit, &back.suggest)
                ),
                (
                    &mark.number,
                    &mark.blob,
                    &mark.note,
                    mark.at_ms,
                    mark.start_ms,
                    mark.end_ms,
                    &mark.stroke,
                    (&mark.track, mark.cue, mark.cue_edit, &mark.suggest)
                ),
                "{block}"
            );
            match (&back.rect, &mark.rect) {
                (Some(back), Some(rect)) => assert!(
                    [
                        back.x - rect.x,
                        back.y - rect.y,
                        back.w - rect.w,
                        back.h - rect.h
                    ]
                    .iter()
                    .all(|difference| difference.abs() < 1e-9),
                    "{block}"
                ),
                (back, rect) => assert_eq!(back, rect),
            }
        }
    }
}

#[test]
fn reading_back_never_panics_on_any_text() {
    // Byte 32 of a pinned copy's name inside a character.
    let hex = "0123456789abcdef0123456789abcde";
    for pinned in [
        format!("/state/media/{hex}é.mp4 (what the owner saw)"),
        format!("kept by Vendetta, not readable in your sandbox (m-{hex}é)"),
    ] {
        let block = format!(
            "{START}the owner marked 1 thing you sent.\n\nVideo 1 a.mp4\n- Pinned copy: {pinned}\n- 2x2, 0:00.010 (10 ms)\n- Mark 1 at 0:00.001 (1 ms). Note: \"n\""
        );
        assert!(parse(&block).is_none());
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let plain = render(&sample(), &items(), &[vec![1], vec![3]], &Voice::default());
    let spoken = render(&sample(), &items(), &[vec![1], vec![3]], &spoken_voice());
    let plain: Vec<char> = plain.chars().collect();
    let spoken: Vec<char> = spoken.chars().collect();
    for round in 0..20_000 {
        let characters = if round % 2 == 0 { &plain } else { &spoken };
        // Random text, and the real block with random edits at random places.
        let length = random.below(200) as usize;
        let _ = parse(&format!("{START}{}", random.text(length)));
        let mut edited = characters.clone();
        for _ in 0..=random.below(4) {
            let at = random.below(edited.len() as u64 + 1) as usize;
            match random.below(3) {
                0 if at < edited.len() => {
                    edited.remove(at);
                }
                _ => {
                    let count = 1 + random.below(3) as usize;
                    let insert: Vec<char> = random.text(count).chars().collect();
                    edited.splice(at..at, insert);
                }
            }
        }
        let _ = parse(&edited.iter().collect::<String>());
    }
}

#[test]
fn validates_places_times_and_pictures() {
    let media = media();
    let marks = sample();
    assert!(validate(&marks, &[vec![1], vec![3]], &media, &HashMap::new(), &[]).is_ok());
    // A time-only mark may be on a picture of its frame.
    assert!(
        validate(
            &marks,
            &[vec![1], vec![3], vec![2]],
            &media,
            &HashMap::new(),
            &[]
        )
        .is_ok()
    );
    let fails = |change: &dyn Fn(&mut Vec<Mark>), pictures: &[Vec<u32>]| {
        let mut changed = marks.clone();
        change(&mut changed);
        validate(&changed, pictures, &media, &HashMap::new(), &[]).is_err()
    };
    let ok = [vec![1], vec![3]];
    assert!(fails(&|m| m[0].number = 2, &ok));
    assert!(fails(&|m| m[0].note = "x".repeat(MAX_NOTE + 1), &ok));
    assert!(fails(&|m| m[0].note = "bell\u{7}".into(), &ok));
    assert!(fails(&|m| m[0].blob = "m-other".into(), &ok));
    assert!(fails(&|m| m[0].at_ms = Some(20_000), &ok));
    assert!(fails(&|m| m[1].end_ms = Some(4000), &ok));
    assert!(fails(&|m| m[1].at_ms = Some(1), &ok));
    assert!(fails(&|m| m[2].at_ms = Some(1), &ok));
    assert!(fails(&|m| m[2].stroke = None, &ok));
    assert!(fails(&|m| m[0].rect.as_mut().unwrap().w = 0.95, &ok));
    assert!(fails(&|m| m[0].rect.as_mut().unwrap().x = f64::NAN, &ok));
    assert!(fails(&|m| m[2].stroke.as_mut().unwrap().width = 0.3, &ok));
    assert!(fails(
        &|m| m[2].stroke.as_mut().unwrap().points.truncate(1),
        &ok
    ));
    assert!(fails(
        &|m| m[2].stroke.as_mut().unwrap().points[0] = [1.2, 0.0],
        &ok
    ));
    assert!(fails(&|m| m[0].stroke = m[2].stroke.clone(), &ok));
    assert!(fails(&|m| m.clear(), &[]));
    // Pictures: every placed mark on one, one frame each, real numbers.
    assert!(fails(&|_| {}, &[vec![1]]));
    assert!(fails(&|_| {}, &[vec![1], vec![3], vec![3]]));
    assert!(fails(&|_| {}, &[vec![1, 3]]));
    assert!(fails(&|_| {}, &[vec![1, 2], vec![3]]));
    assert!(fails(&|_| {}, &[vec![1], vec![3], vec![9]]));
    assert!(fails(&|_| {}, &[vec![1], vec![3], vec![]]));
    let too_many: Vec<Mark> = (1..=21)
        .map(|number| Mark {
            number,
            ..marks[1].clone()
        })
        .collect();
    assert!(validate(&too_many, &[], &media, &HashMap::new(), &[]).is_err());
}

#[test]
fn audio_marks_are_times_named_by_their_file_and_read_back() {
    let media = HashMap::from([(AUDIO.to_owned(), audio())]);
    let at = Mark {
        number: 1,
        blob: AUDIO.into(),
        note: "Cut the attack here".into(),
        at_ms: Some(420),
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let segment = Mark {
        number: 2,
        note: String::new(),
        at_ms: None,
        start_ms: Some(900),
        end_ms: Some(1600),
        ..at.clone()
    };
    let marks = vec![at.clone(), segment.clone()];
    validate(&marks, &[], &media, &HashMap::new(), &[]).unwrap();
    // No region, no picture, and a time within the file.
    let boxed = Mark {
        rect: Some(MarkRect {
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.2,
        }),
        ..at.clone()
    };
    assert!(
        validate(
            &[boxed, segment.clone()],
            &[vec![1]],
            &media,
            &HashMap::new(),
            &[]
        )
        .is_err()
    );
    assert!(validate(&marks, &[vec![1]], &media, &HashMap::new(), &[]).is_err());
    let late = Mark {
        at_ms: Some(1851),
        ..at.clone()
    };
    assert!(validate(&[late], &[], &media, &HashMap::new(), &[]).is_err());
    let timeless = Mark {
        at_ms: None,
        ..at.clone()
    };
    assert!(validate(&[timeless], &[], &media, &HashMap::new(), &[]).is_err());

    let items = vec![Item {
        id: AUDIO.into(),
        media: audio(),
        name: "whoosh-2.mp3".into(),
        sent_from: "/home/owner/film/sfx/whoosh-2.mp3".into(),
        pinned: format!(
            "/state/media/{}0011223344556677889900aabbccddee.mp3 (what the owner heard)",
            &AUDIO[2..]
        ),
        tracks: Vec::new(),
    }];
    let voice = Voice {
        message: false,
        notes: BTreeMap::from([(2, "the tail is too long, fade it out".to_owned())]),
    };
    let block = render(&marks, &items, &[], &voice);
    let expected = format!(
            "Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. Spoken notes and messages are transcriptions; read past misheard words.

Audio 1 whoosh-2.mp3
- Sent from: /home/owner/film/sfx/whoosh-2.mp3
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp3 (what the owner heard)
- 0:01.850 (1850 ms)
- Mark 1 at 0:00.420 (420 ms). Note: \"Cut the attack here\"
- Mark 2 from 0:00.900 to 0:01.600 (900-1600 ms). Spoken note: \"the tail is too long, fade it out\"",
            &AUDIO[2..]
        );
    assert_eq!(block, expected);
    let prompt = format!("Use the second, but\n\n{block}");
    let read = parse(&prompt).unwrap();
    assert_eq!(read.before, "Use the second, but");
    assert_eq!(read.marks, marks);
    assert_eq!(read.voice, voice);
    assert_eq!(read.items[0].media, audio());
    assert_eq!(read.items[0].id, AUDIO);
    assert_eq!(read.items[0].extension.as_deref(), Some("mp3"));
    // A region on an audio item does not read back.
    let boxed = prompt.replace(
        "(420 ms).",
        "(420 ms); rectangle x 0.1000-0.2000, y 0.1000-0.2000 (pixels 0,0 to 0,0).",
    );
    assert!(parse(&boxed).is_none());
}

const NARRATION_ID: &str = "m-5d1c0b9a8f7e6d5c4b3a29180f1e2d3c";
const ONSCREEN_ID: &str = "m-8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d";

fn cue(start_ms: u32, end_ms: u32, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.into(),
    }
}

/// Tracks by their video and ID, as the server keys them.
fn keyed(tracks: &HashMap<String, Track>) -> Tracks {
    tracks
        .values()
        .map(|track| ((track.video.clone(), track.id.clone()), track.clone()))
        .collect()
}

fn tracks() -> HashMap<String, Track> {
    let track = |id: &str, file: &str, role, label: &str, cues| Track {
        id: id.into(),
        video: VIDEO.into(),
        file_name: file.into(),
        role,
        label: label.into(),
        cues,
        sent_from: format!("/home/owner/ads/out/{file}"),
        pinned: format!(
            "/state/media/{}{}.vtt {TRACK_COPY}",
            &id[2..],
            "0".repeat(32)
        ),
    };
    HashMap::from([
        (
            NARRATION_ID.to_owned(),
            track(
                NARRATION_ID,
                "intro.narration.srt",
                SubtitleRole::Narration,
                "Narration",
                vec![
                    cue(0, 2500, "Hey."),
                    cue(3000, 5400, "Scroll the comments on any Tesla post."),
                    cue(
                        8200,
                        10_900,
                        "Most people who hate Teslas have never even driven one.",
                    ),
                ],
            ),
        ),
        (
            ONSCREEN_ID.to_owned(),
            track(
                ONSCREEN_ID,
                "intro.onscreen.srt",
                SubtitleRole::Onscreen,
                "On-screen text",
                vec![cue(0, 2500, "50% OFF"), cue(11_000, 12_400, "Link in bio")],
            ),
        ),
    ])
}

fn cue_mark(number: u32, track: &str, cue: u32, edit: Option<CueEdit>) -> Mark {
    let found = &tracks()[track].cues[(cue as usize).max(1) - 1];
    Mark {
        number,
        blob: VIDEO.into(),
        note: String::new(),
        at_ms: None,
        start_ms: Some(found.start_ms),
        end_ms: Some(found.end_ms),
        rect: None,
        stroke: None,
        track: Some(track.into()),
        cue: Some(cue),
        cue_edit: edit,
        suggest: None,
    }
}

fn cue_marks() -> Vec<Mark> {
    vec![
        Mark {
            suggest: Some("Most of them never drove one.".into()),
            ..cue_mark(1, NARRATION_ID, 3, Some(CueEdit::Change))
        },
        Mark {
            note: "too much".into(),
            ..cue_mark(2, NARRATION_ID, 1, Some(CueEdit::Remove))
        },
        Mark {
            start_ms: None,
            end_ms: None,
            at_ms: Some(11_500),
            suggest: Some("Link in bio.".into()),
            ..cue_mark(3, NARRATION_ID, 3, Some(CueEdit::Add))
        },
        Mark {
            suggest: Some("40% OFF".into()),
            ..cue_mark(4, ONSCREEN_ID, 1, Some(CueEdit::Change))
        },
        Mark {
            note: "different footage under this line".into(),
            ..cue_mark(5, NARRATION_ID, 2, None)
        },
    ]
}

#[test]
fn cue_marks_check_each_kind_against_the_track() {
    let media = media();
    let tracks = tracks();
    let marks = cue_marks();
    validate(&marks, &[], &media, &keyed(&tracks), &[]).unwrap();
    let fails = |change: &dyn Fn(&mut Mark), index: usize| {
        let mut changed = marks.clone();
        change(&mut changed[index]);
        validate(&changed, &[], &media, &keyed(&tracks), &[]).is_err()
    };
    // Times other than the cue's own, a cue it lacks, a region.
    assert!(fails(&|mark| mark.start_ms = Some(8201), 0));
    assert!(fails(&|mark| mark.cue = Some(4), 0));
    assert!(fails(&|mark| mark.cue = Some(0), 0));
    assert!(fails(
        &|mark| mark.rect = Some(MarkRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5
        }),
        0
    ));
    // A change that says what the cue says, or nothing, or too much.
    assert!(fails(
        &|mark| mark.suggest =
            Some("Most people who hate Teslas have never even driven one.".into()),
        0
    ));
    assert!(fails(&|mark| mark.suggest = None, 0));
    assert!(fails(
        &|mark| mark.suggest = Some("x".repeat(MAX_SUGGEST + 1)),
        0
    ));
    assert!(fails(&|mark| mark.suggest = Some("a\u{7}".into()), 0));
    assert!(fails(&|mark| mark.suggest = Some("a\n".repeat(9)), 0));
    // A removal with new text; a new cue before its cue, without text,
    // past the video, or with an end.
    assert!(fails(&|mark| mark.suggest = Some("x".into()), 1));
    assert!(fails(&|mark| mark.at_ms = Some(8000), 2));
    assert!(fails(&|mark| mark.suggest = None, 2));
    assert!(fails(&|mark| mark.at_ms = Some(12_481), 2));
    assert!(fails(&|mark| mark.end_ms = Some(12_000), 2));
    assert!(fails(&|mark| mark.cue = Some(4), 2));
    // A track of another video, or none.
    assert!(fails(&|mark| mark.blob = PHOTO.into(), 3));
    assert!(fails(&|mark| mark.track = Some(OTHER.into()), 3));
    // A note alone needs something said: typed, or spoken.
    assert!(fails(&|mark| mark.note.clear(), 4));
    let mut quiet = marks.clone();
    quiet[4].note.clear();
    assert!(validate(&quiet, &[], &media, &keyed(&tracks), &[5]).is_ok());
    // One mark per cue, but any number of new ones; no pictures.
    let mut twice = marks.clone();
    twice[4] = Mark {
        note: "again".into(),
        ..cue_mark(5, NARRATION_ID, 3, None)
    };
    assert!(validate(&twice, &[], &media, &keyed(&tracks), &[]).is_err());
    let mut adds = marks.clone();
    adds[4] = Mark {
        number: 5,
        at_ms: Some(12_000),
        ..marks[2].clone()
    };
    assert!(validate(&adds, &[], &media, &keyed(&tracks), &[]).is_ok());
    assert!(validate(&marks, &[vec![1]], &media, &keyed(&tracks), &[]).is_err());
}

fn cue_items() -> Vec<Item> {
    let tracks = tracks();
    vec![Item {
        tracks: vec![tracks[NARRATION_ID].clone(), tracks[ONSCREEN_ID].clone()],
        ..items()[0].clone()
    }]
}

#[test]
fn cue_marks_say_which_change_on_which_track_and_read_back() {
    let marks = cue_marks();
    let voice = Voice {
        message: false,
        notes: BTreeMap::from([(5, "the red car shot".to_owned())]),
    };
    let block = render(&marks, &cue_items(), &[], &voice);
    let narration = &tracks()[NARRATION_ID].pinned;
    let onscreen = &tracks()[ONSCREEN_ID].pinned;
    let expected = format!(
            "Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. Narration cues are the voice-over's words: re-voice the lines that change and re-time the cut. On-screen text cues are text drawn on the frames: change the text shown. Suggested: lines are the owner's exact wording. Spoken notes and messages are transcriptions; read past misheard words.

Video 1 intro.mp4
- Sent from: /home/owner/projects/site/out/intro.mp4
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)
- 1920x1080, 0:12.480 (12480 ms)
- Track \"Narration\" (narration) intro.narration.srt
  Sent from: /home/owner/ads/out/intro.narration.srt
  Pinned copy: {narration}
- Track \"On-screen text\" (on-screen text) intro.onscreen.srt
  Sent from: /home/owner/ads/out/intro.onscreen.srt
  Pinned copy: {onscreen}
- Mark 1: change narration cue 3 of \"Narration\" (intro.narration.srt), from 0:08.200 to 0:10.900 (8200-10900 ms).
  Current:   \"Most people who hate Teslas have never even driven one.\"
  Suggested: \"Most of them never drove one.\"
- Mark 2: remove narration cue 1 of \"Narration\" (intro.narration.srt), from 0:00.000 to 0:02.500 (0-2500 ms). Note: \"too much\"
  Current:   \"Hey.\"
- Mark 3: add a narration cue to \"Narration\" (intro.narration.srt) after cue 3, at 0:11.500 (11500 ms).
  Suggested: \"Link in bio.\"
- Mark 4: change on-screen text cue 1 of \"On-screen text\" (intro.onscreen.srt), from 0:00.000 to 0:02.500 (0-2500 ms).
  Current:   \"50% OFF\"
  Suggested: \"40% OFF\"
- Mark 5: note on narration cue 2 of \"Narration\" (intro.narration.srt), from 0:03.000 to 0:05.400 (3000-5400 ms). Note: \"different footage under this line\". Spoken note: \"the red car shot\"
  Current:   \"Scroll the comments on any Tesla post.\"",
            &VIDEO[2..]
        );
    assert_eq!(block, expected);
    let prompt = format!("Fix these.\n\n{block}");
    let read = parse(&prompt).unwrap();
    assert_eq!(read.marks, marks);
    assert_eq!(read.voice, voice);
    assert_eq!(
        read.items[0].tracks,
        [
            ParsedTrack {
                id: NARRATION_ID.into(),
                file_name: "intro.narration.srt".into(),
                role: SubtitleRole::Narration,
                label: "Narration".into(),
            },
            ParsedTrack {
                id: ONSCREEN_ID.into(),
                file_name: "intro.onscreen.srt".into(),
                role: SubtitleRole::Onscreen,
                label: "On-screen text".into(),
            },
        ]
    );
    // A multi-line suggestion with quotes stays on its one line.
    let mut tricky = marks.clone();
    tricky[0].suggest = Some("He said \"no\".\nThen left.".into());
    let block = render(&tricky, &cue_items(), &[], &voice);
    assert!(
        block.contains("  Suggested: \"He said \\\"no\\\".\\nThen left.\"\n"),
        "{block}"
    );
    assert_eq!(parse(&block).unwrap().marks, tricky);
    // A removal that gained a Suggested: line, or a change that lost one,
    // reads back as text.
    let broken = expected.replace(
        "  Current:   \"Hey.\"",
        "  Current:   \"Hey.\"\n  Suggested: \"x\"",
    );
    assert!(parse(&broken).is_none());
    let lost = expected.replace("\n  Suggested: \"40% OFF\"", "");
    assert!(parse(&lost).is_none());
}

#[test]
fn one_track_on_two_videos_takes_marks_on_each() {
    // Byte-identical tracks of two videos share an ID.
    let mut media = media();
    media.insert(OTHER.into(), media[VIDEO].clone());
    let mut tracks = keyed(&tracks());
    let on_other = Track {
        video: OTHER.into(),
        ..tracks[&(VIDEO.to_owned(), NARRATION_ID.to_owned())].clone()
    };
    tracks.insert((OTHER.into(), NARRATION_ID.into()), on_other);
    let first = Mark {
        note: "here".into(),
        ..cue_mark(1, NARRATION_ID, 2, None)
    };
    let second = Mark {
        number: 2,
        blob: OTHER.into(),
        ..first.clone()
    };
    validate(&[first.clone(), second], &[], &media, &tracks, &[]).unwrap();
    // The same cue twice on one video is still one mark too many.
    let again = Mark {
        number: 2,
        ..first.clone()
    };
    assert!(validate(&[first, again], &[], &media, &tracks, &[]).is_err());
}

#[test]
fn a_blocks_lines_are_its_own_whatever_it_quotes() {
    let ends: String = vendetta_app_wire::LINE_BREAKS.iter().collect();
    let within = |text: &str| format!("{text}{ends}x");
    let voice = Voice {
        message: false,
        notes: BTreeMap::from([(5, "the red car shot".to_owned())]),
    };
    let lines = |block: &str| block.split(vendetta_app_wire::LINE_BREAKS).count();
    let plain = lines(&render(&cue_marks(), &cue_items(), &[], &voice));
    let mut marks = cue_marks();
    for mark in &mut marks {
        mark.note = within(&mark.note);
        mark.suggest = mark.suggest.as_deref().map(within);
    }
    let mut items = cue_items();
    for item in &mut items {
        item.name = within(&item.name);
        item.sent_from = within(&item.sent_from);
        for track in &mut item.tracks {
            track.label = within(&track.label);
            track.file_name = within(&track.file_name);
            track.sent_from = within(&track.sent_from);
            for cue in &mut track.cues {
                cue.text = within(&cue.text);
            }
        }
    }
    let voice = Voice {
        message: false,
        notes: BTreeMap::from([(5, within("the red car shot"))]),
    };
    let block = render(&marks, &items, &[], &voice);
    assert_eq!(lines(&block), plain, "{block:?}");
    let read = parse(&block).unwrap();
    assert_eq!((read.marks, read.voice), (marks, voice));
}
