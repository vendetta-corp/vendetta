//! Recordings of any length up to [`MAX_AUDIO_SECONDS`]: decoded once, cut at
//! the caller's limit, split into segments every service takes, and
//! transcribed in order within one total deadline.
use crate::{Audio, MAX_AUDIO_SECONDS, Transcript};
use anyhow::{Result, ensure};
use std::{
    ops::Range,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// Every segment's service sees at most this much, 5.8 MB of 24 kHz WAV:
/// within each service's request limits.
const SEGMENT_SECONDS: usize = 120;
/// A last piece this short joins the segment before it instead.
const SLACK_SECONDS: usize = 10;
/// Where a segment may end early, looking for a pause.
const SEARCH_SECONDS: usize = 15;
/// The longest a whole recording may take, decoding included. A caller's
/// reply time must allow for it.
pub const TOTAL_TIME: Duration = Duration::from_secs(600);

/// One service, one segment at a time.
pub(crate) trait Segmented: Send + Sync {
    /// Each segment's own time, within the total.
    fn timeout_seconds(&self) -> u64;
    /// The text of one canonical WAV segment, trimmed or not; empty when it
    /// holds no speech. A service upload retries transient failures (src/http.rs).
    fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String>;
}

pub(crate) fn transcribe(
    service: &dyn Segmented,
    audio: Audio,
    max_seconds: u32,
    stop: &AtomicBool,
) -> Result<Transcript> {
    ensure!(
        (1..=MAX_AUDIO_SECONDS).contains(&max_seconds),
        "Transcription length must be between 1 and {MAX_AUDIO_SECONDS} seconds"
    );
    let total = Instant::now() + TOTAL_TIME;
    let pcm = audio.into_pcm(max_seconds, stop, total)?;
    let mut texts = Vec::new();
    for range in split(&pcm.samples, pcm.rate) {
        crate::check_running(stop, total)?;
        let deadline = total.min(Instant::now() + Duration::from_secs(service.timeout_seconds()));
        let text = service.segment(&pcm.wav(range), stop, deadline)?;
        let text = text.trim();
        if !text.is_empty() {
            ensure!(
                texts.iter().map(|t: &String| t.len() + 1).sum::<usize>() + text.len()
                    <= crate::MAX_TEXT_BYTES,
                "Transcription service returned empty or oversized text"
            );
            texts.push(text.to_owned());
        }
    }
    Ok(Transcript {
        text: crate::clean_text(texts.join(" "))?,
        seconds: pcm.seconds(),
        cut: pcm.cut,
    })
}

/// Byte ranges of `samples` (16-bit mono at `rate`), each at most
/// [`SEGMENT_SECONDS`] plus the slack of a last piece, ending at the quietest
/// tenth of a second in the last [`SEARCH_SECONDS`] so words are rarely split.
pub(crate) fn split(samples: &[u8], rate: u32) -> Vec<Range<usize>> {
    let rate = rate as usize;
    let count = samples.len() / 2;
    let segment = SEGMENT_SECONDS * rate;
    let frame = (rate / 10).max(1);
    let sample = |index: usize| {
        i64::from(i16::from_le_bytes([
            samples[2 * index],
            samples[2 * index + 1],
        ]))
    };
    let mut ranges = Vec::new();
    let mut start = 0;
    while count - start > segment + SLACK_SECONDS * rate {
        let mut quietest = (i64::MAX, start + segment);
        let mut at = start + segment - SEARCH_SECONDS * rate;
        while at + frame <= start + segment {
            let energy: i64 = (at..at + frame).map(|i| sample(i) * sample(i)).sum();
            if energy < quietest.0 {
                quietest = (energy, at + frame / 2);
            }
            at += frame;
        }
        ranges.push(2 * start..2 * quietest.1);
        start = quietest.1;
    }
    ranges.push(2 * start..2 * count);
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` of a loud tone with a silent tenth of a second at each of `pauses`.
    fn tone(rate: usize, seconds: usize, pauses: &[f64]) -> Vec<u8> {
        let mut samples = Vec::with_capacity(rate * seconds * 2);
        for index in 0..rate * seconds {
            let time = index as f64 / rate as f64;
            let silent = pauses.iter().any(|p| time >= *p && time < p + 0.1);
            let value: i16 = if silent {
                0
            } else if index % 2 == 0 {
                8000
            } else {
                -8000
            };
            samples.extend_from_slice(&value.to_le_bytes());
        }
        samples
    }

    #[test]
    fn short_recordings_are_one_segment() {
        let rate = 1000;
        for seconds in [1, 120, 130] {
            assert_eq!(
                split(&tone(rate, seconds, &[]), rate as u32),
                vec![0..seconds * rate * 2]
            );
        }
    }

    #[test]
    fn long_recordings_split_at_pauses_within_bounds() {
        let rate = 1000;
        // Sixteen minutes, with a pause 110 s into each would-be segment.
        let samples = tone(rate, 960, &[110.0, 220.0, 330.0, 900.0]);
        let ranges = split(&samples, rate as u32);
        assert_eq!(ranges.first().unwrap().start, 0);
        assert_eq!(ranges.last().unwrap().end, samples.len());
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        for range in &ranges {
            let seconds = (range.end - range.start) / 2 / rate;
            assert!(seconds <= SEGMENT_SECONDS + SLACK_SECONDS, "{range:?}");
            assert!(range.end % 2 == 0);
        }
        // The pauses decide the first three cuts, within a tenth of a second.
        for (range, pause) in ranges.iter().zip([110_000, 220_000, 330_000]) {
            assert!(
                (pause..=pause + 100).contains(&(range.end / 2)),
                "{range:?}"
            );
        }
    }

    use crate::audio::wav_file;
    use std::sync::Mutex;

    /// A stand-in service: what each segment says, by its order.
    struct Script {
        answers: Vec<&'static str>,
        heard: Mutex<Vec<usize>>,
        timeout: u64,
        wait: Duration,
    }

    impl Segmented for Script {
        fn timeout_seconds(&self) -> u64 {
            self.timeout
        }

        fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
            let mut heard = self.heard.lock().unwrap();
            let index = heard.len();
            heard.push(wav.len());
            drop(heard);
            std::thread::sleep(self.wait);
            crate::check_running(stop, deadline)?;
            match self.answers.get(index).copied().unwrap_or("more") {
                "fail" => anyhow::bail!("Service failed"),
                text => Ok(text.into()),
            }
        }
    }

    fn script(answers: &[&'static str]) -> Script {
        Script {
            answers: answers.to_vec(),
            heard: Mutex::new(Vec::new()),
            timeout: 60,
            wait: Duration::ZERO,
        }
    }

    fn minutes(minutes: usize) -> Audio {
        Audio::from_bytes(wav_file(8_000, &tone(8_000, minutes * 60, &[]))).unwrap()
    }

    #[test]
    fn sixteen_minutes_are_cut_at_fifteen_and_heard_in_order() {
        let service = script(&["one", " ", "two", "three"]);
        let stop = AtomicBool::new(false);
        let transcript = transcribe(&service, minutes(16), 900, &stop).unwrap();
        // A silent segment adds nothing; the rest join in order.
        assert!(transcript.text.starts_with("one two three more"));
        assert_eq!((transcript.seconds, transcript.cut), (900, true));
        let heard = service.heard.lock().unwrap();
        let total: usize = heard.iter().map(|wav| wav - 44).sum();
        assert_eq!(total, 8_000 * 2 * 900);
        assert!(heard.len() >= 900 / SEGMENT_SECONDS);
        assert!(
            heard
                .iter()
                .all(|wav| wav - 44 <= 8_000 * 2 * (SEGMENT_SECONDS + SLACK_SECONDS))
        );
    }

    #[test]
    fn twenty_minutes_within_the_ceiling_are_heard_whole() {
        let service = script(&[]);
        let transcript = transcribe(
            &service,
            minutes(20),
            MAX_AUDIO_SECONDS,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!((transcript.seconds, transcript.cut), (1200, false));
        assert!(transcript.text.split(' ').count() >= 1200 / SEGMENT_SECONDS);
    }

    #[test]
    fn one_failed_segment_fails_the_whole_recording() {
        let service = script(&["one", "two", "fail", "four"]);
        assert!(transcribe(&service, minutes(16), 900, &AtomicBool::new(false)).is_err());
        // Nothing after the failure was sent.
        assert_eq!(service.heard.lock().unwrap().len(), 3);
        let silent = script(&[" "; 20]);
        assert!(transcribe(&silent, minutes(5), 900, &AtomicBool::new(false)).is_err());
        assert!(transcribe(&script(&[]), minutes(1), 0, &AtomicBool::new(false)).is_err());
        assert!(
            transcribe(
                &script(&[]),
                minutes(1),
                MAX_AUDIO_SECONDS + 1,
                &AtomicBool::new(false)
            )
            .is_err()
        );
    }

    #[test]
    fn a_stop_ends_between_segments() {
        let stop = AtomicBool::new(true);
        let service = script(&[]);
        assert!(transcribe(&service, minutes(16), 900, &stop).is_err());
        assert!(service.heard.lock().unwrap().is_empty());
    }
}
