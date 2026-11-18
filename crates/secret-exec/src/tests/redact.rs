//! The redactor against a plain reference: every occurrence of every form, overlapping or
//! touching ones as one run, whatever the reads.

use super::{Rng, contains};
use crate::redact::{MARKER, Patterns, Redactor, encode, forms_of, redact};

fn forms(values: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut forms = Vec::new();
    for value in values {
        forms_of(value, &mut forms);
    }
    forms.into_iter().map(|form| form.to_vec()).collect()
}

/// The reference: mark each byte any form covers, then write each covered run as a marker.
fn reference(forms: &[Vec<u8>], text: &[u8]) -> Vec<u8> {
    let mut covered = vec![false; text.len()];
    for form in forms.iter().filter(|form| form.len() <= text.len()) {
        for at in 0..=text.len() - form.len() {
            if text[at..].starts_with(form) {
                covered[at..at + form.len()].fill(true);
            }
        }
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if covered[at] {
            out.extend_from_slice(MARKER);
            while at < text.len() && covered[at] {
                at += 1;
            }
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

/// The longest end of `text` that some form starts with and goes past: what may be held.
fn open_tail(forms: &[Vec<u8>], text: &[u8]) -> usize {
    let longest = forms.iter().map(Vec::len).max().unwrap_or(0);
    (1..=text.len().min(longest))
        .rev()
        .find(|&len| {
            let tail = &text[text.len() - len..];
            forms
                .iter()
                .any(|form| form.len() > len && form.starts_with(tail))
        })
        .unwrap_or(0)
}

/// What is left visible between markers holds no form.
fn no_form_survives(forms: &[Vec<u8>], out: &[u8]) -> bool {
    let mut pieces = Vec::new();
    let mut rest = out;
    while let Some(at) = rest
        .windows(MARKER.len())
        .position(|window| window == MARKER)
    {
        pieces.push(&rest[..at]);
        rest = &rest[at + MARKER.len()..];
    }
    pieces.push(rest);
    pieces
        .iter()
        .all(|piece| forms.iter().all(|form| !contains(piece, form)))
}

/// Feeds `text` in reads `size` picks, checking after each that only an open tail is held
/// and that nothing written is ever taken back.
fn stream(
    patterns: &Patterns,
    forms: &[Vec<u8>],
    text: &[u8],
    expected: &[u8],
    mut size: impl FnMut() -> usize,
) -> Vec<u8> {
    let mut redactor = Redactor::new(patterns);
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = (at + size().max(1)).min(text.len());
        redactor.feed(&text[at..end], &mut out);
        at = end;
        assert!(
            redactor.held() == open_tail(forms, &text[..at]),
            "holds exactly the tail that could still grow into a form"
        );
        assert!(expected.starts_with(&out), "what is written is final");
    }
    redactor.finish(&mut out);
    out
}

#[test]
fn streaming_equals_redacting_the_whole_text_however_it_is_split() {
    let mut rng = Rng(0x5eed_cafe_f00d);
    let alphabets: [&[u8]; 3] = [
        b"ab",
        b"abc=+/\n\r",
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdfghijklmnopquvwxyz0123456789+/=-_ \n",
    ];
    for round in 0..400 {
        let alphabet = alphabets[round % alphabets.len()];
        let values: Vec<Vec<u8>> = (0..1 + rng.below(3))
            .map(|_| {
                let len = 1 + rng.below(20);
                rng.text(alphabet, len)
            })
            .collect();
        let refs: Vec<&[u8]> = values.iter().map(Vec::as_slice).collect();
        let forms = forms(&refs);
        let mut text = Vec::new();
        for _ in 0..rng.below(14) {
            match rng.below(5) {
                0 | 1 => {
                    let len = rng.below(12);
                    text.extend(rng.text(alphabet, len));
                }
                2 => text.extend_from_slice(&forms[rng.below(forms.len())]),
                3 => {
                    let form = &forms[rng.below(forms.len())];
                    text.extend_from_slice(&form[..rng.below(form.len())]);
                }
                _ => text.extend_from_slice(&values[rng.below(values.len())]),
            }
        }
        let expected = reference(&forms, &text);
        assert!(
            no_form_survives(&forms, &expected),
            "round {round}: the reference leaves nothing"
        );
        assert!(
            redact(refs.iter().copied(), &text) == expected,
            "round {round}: the whole text at once"
        );
        let patterns = Patterns::new(refs.iter().copied());
        let ones = stream(&patterns, &forms, &text, &expected, || 1);
        assert!(ones == expected, "round {round}: byte by byte");
        let mut sizes = Rng(round as u64 + 1);
        let small = stream(&patterns, &forms, &text, &expected, || sizes.below(5));
        assert!(small == expected, "round {round}: reads of up to 4");
        let large = stream(&patterns, &forms, &text, &expected, || sizes.below(70));
        assert!(large == expected, "round {round}: reads of up to 69");
    }
}

#[test]
fn output_that_cannot_start_a_value_goes_out_at_once() {
    let patterns = Patterns::new([b"hunter2-token".as_slice()]);
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::new();
    redactor.feed(b"Password: ", &mut out);
    assert!(out == b"Password: " && redactor.held() == 0);
    redactor.feed(b"abc hun", &mut out);
    assert!(out == b"Password: abc " && redactor.held() == 3);
    redactor.feed(b"ter2-tok", &mut out);
    assert!(out == b"Password: abc " && redactor.held() == 11);
    redactor.feed(b"en!", &mut out);
    assert!(out == b"Password: abc [secret]!" && redactor.held() == 0);
    // A prefix that never completes is let out as it was.
    redactor.feed(b" hunt", &mut out);
    redactor.finish(&mut out);
    assert!(out == b"Password: abc [secret]! hunt");
}

#[test]
fn a_complete_value_is_marked_without_waiting_for_more() {
    let patterns = Patterns::new([b"tok3n-value".as_slice()]);
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::new();
    redactor.feed(b"token: tok3n-value", &mut out);
    assert!(
        out == b"token: [secret]",
        "the marker goes out before the next read"
    );
    redactor.feed(b"\n", &mut out);
    redactor.finish(&mut out);
    assert!(out == b"token: [secret]\n");
}

#[test]
fn base64_forms_are_caught_at_every_offset() {
    assert!(&encode(b"", crate::redact::STANDARD)[..] == b"");
    for (plain, encoded) in [
        (b"f".as_slice(), b"Zg==".as_slice()),
        (b"fo", b"Zm8="),
        (b"foo", b"Zm9v"),
        (b"foob", b"Zm9vYg=="),
        (b"fooba", b"Zm9vYmE="),
        (b"foobar", b"Zm9vYmFy"),
    ] {
        assert!(&encode(plain, crate::redact::STANDARD)[..] == encoded);
    }
    assert!(&encode(&[0xfb, 0xff], crate::redact::STANDARD)[..] == b"+/8=");
    assert!(&encode(&[0xfb, 0xff], crate::redact::URL_SAFE)[..] == b"-_8=");

    let value = b"s3cr3t-T0ken_value!?>";
    let forms = forms(&[value]);
    for alphabet in [crate::redact::STANDARD, crate::redact::URL_SAFE] {
        let padded = encode(value, alphabet);
        let unpadded = &padded[..padded.iter().take_while(|&&c| c != b'=').count()];
        for form in [&padded[..], unpadded] {
            let out = redact(
                [value.as_slice()],
                &[b"x ".as_slice(), form, b" y"].concat(),
            );
            assert!(out == b"x [secret] y", "the value's own base64");
        }
        for user in ["", "u", "us", "use", "user", "user1"] {
            let credentials = [user.as_bytes(), b":", value, b"; more"].concat();
            let header = [
                b"Authorization: Basic ".as_slice(),
                &encode(&credentials, alphabet),
            ]
            .concat();
            let out = redact([value.as_slice()], &header);
            assert!(contains(&out, MARKER), "{user:?}: marked");
            assert!(no_form_survives(&forms, &out), "{user:?}: nothing left");
            let visible = out.len() - MARKER.len() - b"Authorization: Basic ".len();
            let around = (user.len() + 1).div_ceil(3) * 4 + b"; more".len().div_ceil(3) * 4 + 4;
            assert!(
                visible <= around,
                "{user:?}: only what surrounds it is visible"
            );
        }
    }
}

#[test]
fn a_value_is_caught_without_its_trailing_line_breaks_which_stay() {
    let value = b"-----KEY-----\nabcdef\n-----END-----\n";
    let out = redact(
        [value.as_slice()],
        b"cat: -----KEY-----\nabcdef\n-----END-----!",
    );
    assert!(out == b"cat: [secret]!");
    let out = redact(
        [value.as_slice()],
        b"-----KEY-----\nabcdef\n-----END-----\ndone\n",
    );
    assert!(out == b"[secret]\ndone\n", "the line break stays");
    assert!(redact([b"\n\r\n".as_slice()], b"a\nb\r\n") == b"a\nb\r\n");
}

#[test]
fn overlapping_and_touching_values_are_one_run() {
    let values = [b"abcd".as_slice(), b"cdef"];
    assert!(redact(values, b"xabcdefy") == b"x[secret]y");
    assert!(redact(values, b"xabcdabcdy") == b"x[secret]y");
    assert!(redact(values, b"xabcd-abcdy") == b"x[secret]-[secret]y");
}

#[test]
fn without_values_everything_passes() {
    let patterns = Patterns::new(std::iter::empty());
    assert!(patterns.is_empty());
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::new();
    redactor.feed(b"plain output", &mut out);
    assert!(out == b"plain output" && redactor.held() == 0);
    assert!(
        redact([b"".as_slice()], b"text") == b"text",
        "an empty value is none"
    );
}

#[test]
fn the_largest_values_are_caught_in_a_long_stream() {
    let mut rng = Rng(42);
    let values: Vec<Vec<u8>> = (0..3).map(|_| rng.bytes(crate::MAX_VALUE)).collect();
    let refs: Vec<&[u8]> = values.iter().map(Vec::as_slice).collect();
    let forms = forms(&refs);
    let mut text = Vec::new();
    for round in 0..12 {
        let len = rng.below(40_000);
        text.extend(rng.bytes(len));
        text.extend_from_slice(&forms[(round * 7) % forms.len()]);
    }
    let expected = reference(&forms, &text);
    let patterns = Patterns::new(refs.iter().copied());
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = (at + 1 + rng.below(9000)).min(text.len());
        redactor.feed(&text[at..end], &mut out);
        at = end;
    }
    redactor.finish(&mut out);
    assert!(out == expected);
    assert!(no_form_survives(&forms, &out));
}

#[test]
fn a_repetitive_value_costs_linear_time() {
    // Runs of `a` as long as the value are covered; shorter ones are not. Byte by byte, a
    // redactor that rescanned or moved its held bytes on every read would take minutes.
    let value = vec![b'a'; crate::MAX_VALUE];
    let patterns = Patterns::new([value.as_slice()]);
    let runs = [
        100,
        crate::MAX_VALUE,
        20_000,
        crate::MAX_VALUE - 1,
        70_000,
        5,
    ];
    let mut text = Vec::new();
    let mut expected = Vec::new();
    for len in runs.iter().cycle().take(30) {
        text.extend(std::iter::repeat_n(b'a', *len));
        text.push(b'b');
        if *len >= crate::MAX_VALUE {
            expected.extend_from_slice(MARKER);
        } else {
            expected.extend(std::iter::repeat_n(b'a', *len));
        }
        expected.push(b'b');
    }
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::new();
    for byte in text.chunks(1) {
        redactor.feed(byte, &mut out);
        assert!(redactor.held() < crate::MAX_VALUE);
    }
    redactor.finish(&mut out);
    assert!(out == expected);
}
