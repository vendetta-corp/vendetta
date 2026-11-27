//! Search folding: text as a search compares it, ignoring case and
//! diacritics as Foundation's `.caseInsensitive, .diacriticInsensitive` do.
//! Each character is decomposed, its combining marks dropped, and the rest
//! case folded, ß to "ss" and ligatures to their letters included.
use crate::fold_tables::{ASTRAL, BMP, MARKS};

fn is_mark(c: char) -> bool {
    let c = c as u32;
    MARKS
        .binary_search_by(|&(start, end)| {
            if end < c {
                std::cmp::Ordering::Less
            } else if start > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// The character's base: decomposed, without its marks; `None` when nothing is left.
fn base(c: char) -> Option<char> {
    let code = c as u32;
    // Hangul syllables stay whole: their parts are letters, not marks.
    let found = if code <= 0xFFFF {
        BMP.binary_search_by_key(&(code as u16), |&(c, _)| c)
            .ok()
            .map(|at| BMP[at].1 as u32)
    } else {
        ASTRAL
            .binary_search_by_key(&code, |&(c, _)| c)
            .ok()
            .map(|at| ASTRAL[at].1)
    };
    match found {
        Some(0) => None,
        Some(base) => char::from_u32(base),
        None if is_mark(c) => None,
        None => Some(c),
    }
}

/// Full case foldings that differ from lowercasing (CaseFolding.txt).
fn special(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' | 'ẞ' => "ss",
        'ς' => "σ",
        'ſ' => "s",
        'ϐ' => "β",
        'ϑ' => "θ",
        'ϕ' => "φ",
        'ϖ' => "π",
        'ϰ' => "κ",
        'ϱ' => "ρ",
        'ϵ' => "ε",
        'ŉ' => "ʼn",
        'ﬀ' => "ff",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        'ﬃ' => "ffi",
        'ﬄ' => "ffl",
        'ﬅ' | 'ﬆ' => "st",
        'և' => "եւ",
        'ﬓ' => "մն",
        'ﬔ' => "մե",
        'ﬕ' => "մի",
        'ﬖ' => "վն",
        'ﬗ' => "մխ",
        _ => return None,
    })
}

fn push_folded(c: char, out: &mut String) {
    if let Some(folded) = special(c) {
        out.push_str(folded);
    } else {
        out.extend(c.to_lowercase());
    }
}

/// Text as a search compares it.
#[cfg_attr(feature = "ffi", uniffi::export(name = "fold_text"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = foldText))]
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        if let Some(base) = base(c) {
            push_folded(base, &mut out);
        }
    }
    out
}

/// A query found in texts, ignoring case and diacritics.
pub struct Matcher {
    folded: String,
}

impl Matcher {
    pub fn new(query: &str) -> Self {
        Self {
            folded: fold(query),
        }
    }

    pub fn matches(&self, text: &str) -> bool {
        if text.is_ascii() && self.folded.is_ascii() {
            let needle = self.folded.as_bytes();
            return needle.is_empty()
                || text
                    .as_bytes()
                    .windows(needle.len())
                    .any(|window| window.eq_ignore_ascii_case(needle));
        }
        fold(text).contains(&self.folded)
    }
}
