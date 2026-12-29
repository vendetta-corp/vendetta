//! How fast a reply being written runs onto the screen, shared by all clients.
//! Pure: from the text held, how much is shown now, the time since the last
//! advance, and whether the reply is already whole, returns how much to show
//! now — always on an extended grapheme cluster boundary, never inside one.

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// Steady-stream lag target (s): keeps shown text ~120–220 ms behind held text
/// (~200–300 ms behind the live stream when chunks arrive every ~150 ms).
const TAU_S: f64 = 0.20;
/// Minimum smooth flow when only a little is behind (graphemes/s).
const MIN_RATE: f64 = 60.0;
/// Above this backlog (graphemes), catch up smoothly so a large burst finishes
/// within half a second.
const BURST_AT: f64 = 80.0;
const BURST_TAU_S: f64 = 0.020;

/// When the reply is whole (its row arrived or `source` is set), drain the
/// remaining tail quickly without jumping.
const FINISH_MIN_RATE: f64 = 180.0;
const FINISH_TAU_S: f64 = 0.05;
const FINISH_BURST_TAU_S: f64 = 0.03;

/// Snap `byte_offset` down to a valid extended grapheme cluster boundary in
/// `text`, clamped to `text.len()`. O(1) amortized via `GraphemeCursor`.
pub fn clamp_boundary(text: &str, byte_offset: usize) -> usize {
    if byte_offset >= text.len() {
        return text.len();
    }
    if byte_offset == 0 {
        return 0;
    }
    // Snap down to a UTF-8 char boundary first.
    let mut pos = byte_offset;
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    if pos == 0 {
        return 0;
    }
    let mut cursor = GraphemeCursor::new(pos, text.len(), true);
    if cursor.is_boundary(text, 0).unwrap_or(true) {
        return pos;
    }
    cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// How many graphemes to advance for a given `backlog`, elapsed `dt_s`, and
/// `finishing` flag. Uses exact exponential decay so a large backlog smoothly
/// decelerates without ever dumping everything in a single frame.
fn step_graphemes(backlog: usize, dt_s: f64, finishing: bool) -> f64 {
    let b = backlog as f64;
    let (min_rate, tau, burst_tau) = if finishing {
        (FINISH_MIN_RATE, FINISH_TAU_S, FINISH_BURST_TAU_S)
    } else {
        (MIN_RATE, TAU_S, BURST_TAU_S)
    };
    let normal = b.min(BURST_AT);
    let excess = (b - BURST_AT).max(0.0);
    // Exact exponential decay on each band plus the minimum smooth floor.
    let base_step = min_rate * dt_s + normal * (1.0 - (-dt_s / tau).exp());
    let burst_step = excess * (1.0 - (-dt_s / burst_tau).exp());
    base_step + burst_step
}

/// How many UTF-8 bytes of the unshown suffix `tail` to reveal now, given
/// `dt_ms` milliseconds elapsed since the last advance and whether the reply
/// is `finishing` (whole: its row arrived or `source` is set).
///
/// Always returns a valid extended grapheme cluster boundary in `tail`
/// (`0..=tail.len()`). Returns `0` when `dt_ms` is too small for a single
/// grapheme at the current pace, so callers at 60 Hz and 120 Hz advance at
/// the same wall-clock rate by keeping `dt_ms` from the last advance.
pub fn advance_tail(tail: &str, dt_ms: f64, finishing: bool) -> usize {
    if tail.is_empty() || !dt_ms.is_finite() || dt_ms <= 0.0 {
        return 0;
    }
    let backlog = tail.graphemes(true).count();
    if backlog == 0 {
        return tail.len();
    }
    let dt_s = dt_ms / 1000.0;
    let step_f = step_graphemes(backlog, dt_s, finishing);
    let step = if !step_f.is_finite() {
        backlog
    } else if step_f < 1.0 {
        0
    } else {
        step_f.round() as usize
    };
    if step == 0 {
        return 0;
    }
    if step >= backlog {
        return tail.len();
    }
    tail.grapheme_indices(true)
        .nth(step)
        .map_or(tail.len(), |(idx, _)| idx)
}

/// How many UTF-8 bytes of `held` to show now, given `shown` UTF-8 bytes
/// currently shown, `dt_ms` milliseconds since the last advance, and whether
/// the reply is `finishing`.
///
/// Always returns a valid extended grapheme cluster boundary in `held`,
/// with `clamp_boundary(held, shown) <= result <= held.len()`.
pub fn advance(held: &str, shown: usize, dt_ms: f64, finishing: bool) -> usize {
    let base = clamp_boundary(held, shown);
    if base >= held.len() {
        return held.len();
    }
    base + advance_tail(&held[base..], dt_ms, finishing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate frame-by-frame display at `fps` Hz until caught up (or `max_ms`).
    /// Returns `(elapsed_ms, steps_per_frame_graphemes)`.
    fn drain(text: &str, fps: f64, finishing: bool, max_ms: f64) -> (f64, Vec<usize>) {
        let frame_ms = 1000.0 / fps;
        let mut shown = 0usize;
        let mut last_advance = 0.0f64;
        let mut t = 0.0f64;
        let mut steps = Vec::new();
        while shown < text.len() && t < max_ms {
            t += frame_ms;
            let next = advance(text, shown, t - last_advance, finishing);
            assert!(next >= shown && next <= text.len());
            assert!(text.is_char_boundary(next));
            if next > shown {
                let g = text[shown..next].graphemes(true).count();
                steps.push(g);
                shown = next;
                last_advance = t;
            }
        }
        assert_eq!(shown, text.len(), "did not finish within {max_ms} ms");
        (t, steps)
    }

    #[test]
    fn small_piece_flows_smoothly_a_few_letters_per_frame() {
        let text = "Hello, world!"; // 13 graphemes
        let (elapsed, steps) = drain(text, 60.0, false, 1000.0);
        // Should take multiple frames (smooth, not one jump) and finish quickly.
        assert!(steps.len() >= 6, "steps: {steps:?}");
        assert!(
            steps.iter().copied().max().unwrap() <= 3,
            "steps: {steps:?}"
        );
        assert!(elapsed <= 350.0, "elapsed {elapsed} ms");
    }

    #[test]
    fn large_burst_catches_up_within_half_a_second() {
        for size in [300, 1000, 5000] {
            let text = "a".repeat(size);
            let (elapsed, steps) = drain(&text, 60.0, false, 1000.0);
            assert!(
                elapsed <= 550.0,
                "burst of {size} took {elapsed:.1} ms (> 550 ms)"
            );
            // Smoothly decelerates: never dumps the whole burst in 1 frame.
            assert!(steps.len() >= 10, "burst of {size} steps: {steps:?}");
            assert!(
                steps[0] < size,
                "burst of {size} jumped all at once: {}",
                steps[0]
            );
        }
    }

    #[test]
    fn steady_stream_stays_200_to_300ms_behind_with_even_steps() {
        // Simulate chunks arriving every 150 ms at 150, 300, and 450 chars/sec.
        for cps in [150usize, 300, 450] {
            let chunk_size = (cps * 150) / 1000;
            let total_chunks = 20;
            let full = "x".repeat(chunk_size * total_chunks);
            let frame_ms = 1000.0 / 60.0;
            let mut shown = 0usize;
            let mut last_advance = 0.0f64;
            let mut t = 0.0f64;
            let mut lags_ms = Vec::new();
            let mut max_step = 0usize;

            for _ in 0..(total_chunks * 9) {
                t += frame_ms;
                let chunks_arrived = ((t / 150.0).floor() as usize + 1).min(total_chunks);
                let held_len = chunks_arrived * chunk_size;
                let held = &full[..held_len];
                let next = advance(held, shown, t - last_advance, false);
                if next > shown {
                    max_step = max_step.max(next - shown);
                    shown = next;
                    last_advance = t;
                }
                // After warm-up (chunk 5..18), sample lag in ms = backlog / cps * 1000
                if chunks_arrived >= 5 && chunks_arrived <= 18 {
                    let backlog = held_len - shown;
                    lags_ms.push(backlog as f64 / cps as f64 * 1000.0);
                }
            }
            let avg_lag = lags_ms.iter().sum::<f64>() / lags_ms.len() as f64;
            assert!(
                (100.0..=300.0).contains(&avg_lag),
                "cps={cps}: avg lag {avg_lag:.1} ms out of target range"
            );
            // Steps are much smaller than the 150ms chunk size.
            assert!(
                max_step < chunk_size / 2,
                "cps={cps}: max_step={max_step}, chunk_size={chunk_size}"
            );
        }
    }

    #[test]
    fn finishing_drains_quickly_without_jumping() {
        let text = "a".repeat(60);
        let (elapsed, steps) = drain(&text, 60.0, true, 500.0);
        assert!(elapsed <= 180.0, "finishing took {elapsed:.1} ms");
        assert!(steps.len() >= 3, "finishing should still flow: {steps:?}");
    }

    #[test]
    fn never_splits_grapheme_clusters() {
        // Combining acute accent, ZWJ family emoji, regional flag, skin tone, CRLF.
        let text = "e\u{0301}👨‍👩‍👧‍👦🇧🇬👋🏽\r\nOK";
        let expected_boundaries: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect();

        let mut shown = 0;
        let mut last = 0.0;
        let mut t = 0.0;
        while shown < text.len() {
            t += 16.67;
            let next = advance(text, shown, t - last, false);
            assert!(
                expected_boundaries.contains(&next),
                "split inside grapheme at byte {next}; valid: {expected_boundaries:?}"
            );
            if next > shown {
                shown = next;
                last = t;
            }
        }
        assert_eq!(shown, text.len());

        // Passing a mid-grapheme byte offset snaps down cleanly to a grapheme boundary.
        let inside_emoji = text.find('👨').unwrap() + 4; // inside ZWJ sequence
        let snapped = clamp_boundary(text, inside_emoji);
        assert_eq!(snapped, text.find('👨').unwrap());
    }

    #[test]
    fn sixty_hz_and_120_hz_run_at_same_wall_clock_speed() {
        let text = "The quick brown fox jumps over the lazy dog. ".repeat(4);
        let (t60, _) = drain(&text, 60.0, false, 1000.0);
        let (t120, _) = drain(&text, 120.0, false, 1000.0);
        assert!(
            (t60 - t120).abs() <= 80.0,
            "60 Hz ({t60:.1} ms) and 120 Hz ({t120:.1} ms) diverged"
        );
    }

    #[test]
    fn edge_cases_are_safe() {
        assert_eq!(advance("", 0, 16.0, false), 0);
        assert_eq!(advance("hello", 5, 16.0, false), 5);
        assert_eq!(advance("hello", 99, 16.0, false), 5);
        assert_eq!(advance("hello", 2, 0.0, false), 2);
        assert_eq!(advance("hello", 2, -10.0, false), 2);
        assert_eq!(advance("hello", 2, f64::NAN, false), 2);
        assert_eq!(advance("hello", 2, f64::INFINITY, false), 2);
        assert_eq!(advance_tail("", 16.0, false), 0);
        assert_eq!(advance_tail("hello", 0.0, false), 0);
    }
}
