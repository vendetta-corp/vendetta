//! The microphone, through CPAL: native PipeWire on Linux and CoreAudio on
//! macOS. Samples stay in memory, are downmixed to mono 16-bit PCM, and come
//! back as WAV segments, each one transcription's worth, while recording goes
//! on. The recorder writes nothing; a session keeps each segment until its text
//! is delivered.
use anyhow::{Context, Result, anyhow, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Device, FromSample, Sample, SampleFormat, SizedSample, Stream, SupportedStreamConfigRange,
};
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};

/// What the transcription services handle best.
const PREFERRED_RATE: u32 = 24_000;
/// A shorter press is an accident, not speech.
const MIN_DURATION: Duration = Duration::from_millis(350);
/// RMS amplitude below which a 20 ms window is silence.
const SILENCE_THRESHOLD: i16 = 32;
/// Room between a segment's limit and what its buffer holds.
const SEGMENT_MARGIN: Duration = Duration::from_secs(10);

/// A source of one recording at a time.
pub trait Recorder: Send {
    /// Open the microphone and start recording; returns the device's name.
    fn start(&mut self) -> Result<String>;
    /// What was recorded since the last segment, as a 16-bit mono WAV, while
    /// recording goes on; `None` when it holds no speech.
    fn segment(&mut self) -> Result<Option<Vec<u8>>>;
    /// The longest a segment may grow before it is taken: one transcription's
    /// worth at the microphone's rate.
    fn segment_limit(&self) -> Duration;
    /// Stop and return the rest of the recording, as [`Recorder::segment`].
    fn stop(&mut self) -> Result<Option<Vec<u8>>>;
    /// Stop and discard the recording.
    fn cancel(&mut self);
    /// The current perceptual input level, 0–1000.
    fn level(&self) -> u16;
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// The available microphones; `id` or `name` selects one in the settings.
pub fn devices() -> Result<Vec<InputDevice>> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|device| device.id().ok())
        .map(|id| id.to_string());
    Ok(host
        .input_devices()
        .context("The microphones could not be listed")?
        .filter(|device| records_sound(&host, device))
        .map(|device| {
            let name = device.to_string();
            let id = device
                .id()
                .map(|id| id.to_string())
                .unwrap_or_else(|_| name.clone());
            InputDevice {
                default: default_id.as_deref() == Some(id.as_str()),
                id,
                name,
            }
        })
        .collect())
}

/// Whether `device` records sound rather than what plays: PipeWire also offers
/// each output, such as speakers, as a device recording its playback.
fn records_sound(host: &cpal::Host, device: &cpal::Device) -> bool {
    #[cfg(target_os = "linux")]
    if host.id() == cpal::HostId::PipeWire {
        return device
            .description()
            .is_ok_and(|description| description.direction() == cpal::DeviceDirection::Input);
    }
    let _ = (host, device);
    true
}

/// The microphone `device` names, or in a `test-hooks` build with
/// `VENDETTA_TEST_MICROPHONE=tone` a stand-in that records a steady tone, so
/// tests need no audio device.
pub fn microphone(device: Option<String>) -> Box<dyn Recorder> {
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("VENDETTA_TEST_MICROPHONE").is_some_and(|value| value == "tone") {
        return Box::new(Tone::default());
    }
    Box::new(Microphone::new(device))
}

/// A stand-in microphone: a 440 Hz tone at the preferred rate for as long as
/// it records, cut and stopped by the same rules as [`Microphone`]. Never
/// shipped: only tests and `test-hooks` builds have it.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Default)]
pub struct Tone {
    /// When recording started, and when the current segment did.
    started: Option<(Instant, Instant)>,
}

#[cfg(any(test, feature = "test-hooks"))]
impl Tone {
    fn take(&mut self) -> Result<Vec<i16>> {
        let (_, segment) = self
            .started
            .as_mut()
            .ok_or_else(|| anyhow!("No recording is active"))?;
        let count = maximum_samples(PREFERRED_RATE, segment.elapsed())?;
        *segment = Instant::now();
        Ok((0..count)
            .map(|n| {
                let phase = 2.0 * std::f64::consts::PI * 440.0 * n as f64;
                (12_000.0 * (phase / f64::from(PREFERRED_RATE)).sin()) as i16
            })
            .collect())
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl Recorder for Tone {
    fn start(&mut self) -> Result<String> {
        ensure!(self.started.is_none(), "A recording is already active");
        let now = Instant::now();
        self.started = Some((now, now));
        Ok("Test tone".into())
    }

    fn segment(&mut self) -> Result<Option<Vec<u8>>> {
        let samples = self.take()?;
        speech(&samples, PREFERRED_RATE)
    }

    fn segment_limit(&self) -> Duration {
        hold(PREFERRED_RATE).saturating_sub(SEGMENT_MARGIN)
    }

    fn stop(&mut self) -> Result<Option<Vec<u8>>> {
        let samples = self.take()?;
        let (started, _) = self.started.take().expect("taken above");
        ensure!(
            started.elapsed() >= MIN_DURATION,
            "The shortcut was released too quickly"
        );
        speech(&samples, PREFERRED_RATE)
    }

    fn cancel(&mut self) {
        self.started = None;
    }

    fn level(&self) -> u16 {
        if self.started.is_some() {
            perceptual_level(&[8_485])
        } else {
            0
        }
    }
}

pub struct Microphone {
    device: Option<String>,
    level: Arc<AtomicU16>,
    capture: Option<Capture>,
}

struct Capture {
    _stream: Stream,
    samples: Arc<Mutex<Vec<i16>>>,
    failed: Arc<AtomicBool>,
    started: Instant,
    rate: u32,
    /// The samples a segment's buffer holds.
    maximum: usize,
}

/// The longest one segment may be, whatever the service takes at once.
pub(crate) const SEGMENT_SECONDS: u32 = 300;
/// The most one segment's WAV may hold.
pub(crate) const SEGMENT_BYTES: usize = 20 * 1024 * 1024;

/// One segment's worth at `rate`: its time limit, or its size limit for
/// 16-bit mono WAV.
fn hold(rate: u32) -> Duration {
    let fit = (SEGMENT_BYTES as u64 - 44) / (2 * u64::from(rate.max(1)));
    Duration::from_secs(u64::from(SEGMENT_SECONDS).min(fit))
}

#[derive(Clone)]
struct Buffers {
    samples: Arc<Mutex<Vec<i16>>>,
    failed: Arc<AtomicBool>,
    level: Arc<AtomicU16>,
}

impl Microphone {
    /// `device` names a microphone by ID or name; `None` is the default input.
    pub fn new(device: Option<String>) -> Self {
        Self {
            device,
            level: Arc::new(AtomicU16::new(0)),
            capture: None,
        }
    }

    fn selected(&self) -> Result<Device> {
        let host = cpal::default_host();
        let Some(requested) = self.device.as_deref() else {
            return host
                .default_input_device()
                .ok_or_else(|| anyhow!("No microphone is available"));
        };
        host.input_devices()
            .context("The microphones could not be listed")?
            .find(|device| {
                device.to_string() == requested
                    || device.id().is_ok_and(|id| id.to_string() == requested)
            })
            .ok_or_else(|| anyhow!("The microphone `{requested}` was not found"))
    }
}

impl Recorder for Microphone {
    fn start(&mut self) -> Result<String> {
        ensure!(self.capture.is_none(), "A recording is already active");
        self.level.store(0, Ordering::Relaxed);
        let device = self.selected()?;
        let name = device.to_string();
        let supported = choose_config(&device)?;
        let format = supported.sample_format();
        let config = supported.config();
        let rate = config.sample_rate;
        let channels = usize::from(config.channels);
        let maximum = maximum_samples(rate, hold(rate))?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(maximum)
            .map_err(|_| anyhow!("The recording is too large"))?;
        let buffers = Buffers {
            samples: Arc::new(Mutex::new(buffer)),
            failed: Arc::new(AtomicBool::new(false)),
            level: self.level.clone(),
        };
        let float = |sample: f64| (sample.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i32;
        let b = buffers.clone();
        let stream = match format {
            SampleFormat::I8 => build::<i8, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::I16 => build::<i16, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::I24 => {
                build::<cpal::I24, _>(&device, config, channels, maximum, b, integer)
            }
            SampleFormat::I32 => build::<i32, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::I64 => build::<i64, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::U8 => build::<u8, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::U16 => build::<u16, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::U24 => {
                build::<cpal::U24, _>(&device, config, channels, maximum, b, integer)
            }
            SampleFormat::U32 => build::<u32, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::U64 => build::<u64, _>(&device, config, channels, maximum, b, integer),
            SampleFormat::F32 => build::<f32, _>(&device, config, channels, maximum, b, move |s| {
                float(f64::from(s))
            }),
            SampleFormat::F64 => build::<f64, _>(&device, config, channels, maximum, b, float),
            _ => bail!("The microphone has no supported PCM sample format"),
        }
        .map_err(|_| anyhow!("The microphone stream could not be created"))?;
        stream
            .play()
            .map_err(|_| anyhow!("The microphone stream could not be started"))?;
        self.capture = Some(Capture {
            _stream: stream,
            samples: buffers.samples,
            failed: buffers.failed,
            started: Instant::now(),
            rate,
            maximum,
        });
        Ok(name)
    }

    fn segment(&mut self) -> Result<Option<Vec<u8>>> {
        let capture = self
            .capture
            .as_ref()
            .ok_or_else(|| anyhow!("No recording is active"))?;
        ensure!(
            !capture.failed.load(Ordering::Acquire),
            "The microphone stream stopped unexpectedly"
        );
        // The next segment's buffer, made here rather than as samples arrive.
        let mut fresh = Vec::new();
        fresh
            .try_reserve_exact(capture.maximum)
            .map_err(|_| anyhow!("The recording is too large"))?;
        let samples = std::mem::replace(
            &mut *capture
                .samples
                .lock()
                .map_err(|_| anyhow!("The microphone stream stopped unexpectedly"))?,
            fresh,
        );
        speech(&samples, capture.rate)
    }

    fn segment_limit(&self) -> Duration {
        let rate = self
            .capture
            .as_ref()
            .map_or(PREFERRED_RATE, |capture| capture.rate);
        hold(rate).saturating_sub(SEGMENT_MARGIN)
    }

    fn stop(&mut self) -> Result<Option<Vec<u8>>> {
        let capture = self
            .capture
            .take()
            .ok_or_else(|| anyhow!("No recording is active"))?;
        self.level.store(0, Ordering::Relaxed);
        let duration = capture.started.elapsed();
        // Read before closing: PipeWire reports its own teardown as a disconnect.
        let failed = capture.failed.load(Ordering::Acquire);
        drop(capture._stream);
        ensure!(!failed, "The microphone stream stopped unexpectedly");
        let samples = std::mem::take(
            &mut *capture
                .samples
                .lock()
                .map_err(|_| anyhow!("The microphone stream stopped unexpectedly"))?,
        );
        ensure!(
            duration >= MIN_DURATION,
            "The shortcut was released too quickly"
        );
        speech(&samples, capture.rate)
    }

    fn cancel(&mut self) {
        self.level.store(0, Ordering::Relaxed);
        self.capture = None;
    }

    fn level(&self) -> u16 {
        if self.capture.is_some() {
            self.level.load(Ordering::Relaxed)
        } else {
            0
        }
    }
}

fn choose_config(device: &Device) -> Result<cpal::SupportedStreamConfig> {
    let mut supported: Vec<SupportedStreamConfigRange> = device
        .supported_input_configs()
        .context("The microphone's formats could not be read")?
        .filter(|config| !config.sample_format().is_dsd())
        .collect();
    supported.sort_by_key(score);
    let chosen = supported
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("The microphone has no supported PCM sample format"))?;
    let rate = PREFERRED_RATE.clamp(chosen.min_sample_rate(), chosen.max_sample_rate());
    Ok(chosen.with_sample_rate(rate))
}

/// Prefer mono, then the rate nearest 24 kHz, then 16-bit integer samples.
fn score(config: &SupportedStreamConfigRange) -> (u8, u32, u8) {
    let channels = if config.channels() == 1 { 0 } else { 1 };
    let rate = PREFERRED_RATE.clamp(config.min_sample_rate(), config.max_sample_rate());
    let format = match config.sample_format() {
        SampleFormat::I16 => 0,
        SampleFormat::F32 => 1,
        SampleFormat::I24 | SampleFormat::I32 => 2,
        SampleFormat::U16 | SampleFormat::U24 | SampleFormat::U32 => 3,
        SampleFormat::I8 | SampleFormat::I64 | SampleFormat::U8 | SampleFormat::U64 => 4,
        SampleFormat::F64 => 5,
        _ => 6,
    };
    (channels, rate.abs_diff(PREFERRED_RATE), format)
}

fn build<T, Convert>(
    device: &Device,
    config: cpal::StreamConfig,
    channels: usize,
    maximum: usize,
    buffers: Buffers,
    convert: Convert,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + Copy + Send + 'static,
    Convert: Fn(T) -> i32 + Copy + Send + 'static,
{
    let Buffers {
        samples,
        failed,
        level,
    } = buffers;
    device.build_input_stream(
        config,
        move |data: &[T], _| append(data, channels, maximum, &samples, &level, convert),
        move |_error| failed.store(true, Ordering::Release),
        None,
    )
}

fn integer<T>(sample: T) -> i32
where
    T: Sample,
    i16: FromSample<T>,
{
    i32::from(sample.to_sample::<i16>())
}

fn append<T: Copy>(
    input: &[T],
    channels: usize,
    maximum: usize,
    output: &Mutex<Vec<i16>>,
    level: &AtomicU16,
    convert: impl Fn(T) -> i32,
) {
    let Ok(mut output) = output.lock() else {
        return;
    };
    if output.len() >= maximum || channels == 0 {
        return;
    }
    let start = output.len();
    let remaining = maximum - output.len();
    output.extend(input.chunks_exact(channels).take(remaining).map(|frame| {
        let sum: i64 = frame.iter().map(|sample| i64::from(convert(*sample))).sum();
        (sum / channels as i64).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    }));
    level.store(perceptual_level(&output[start..]), Ordering::Relaxed);
}

/// The square root of the normalized RMS, scaled to 0–1000, so quiet speech
/// still moves the waveform.
fn perceptual_level(samples: &[i16]) -> u16 {
    if samples.is_empty() {
        return 0;
    }
    let mean_square = samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum::<f64>()
        / samples.len() as f64;
    let rms = (mean_square.sqrt() / 32_768.0).clamp(0.0, 1.0);
    (rms.sqrt() * 1_000.0).round() as u16
}

fn maximum_samples(rate: u32, duration: Duration) -> Result<usize> {
    const NANOS: u128 = 1_000_000_000;
    let scaled = u128::from(rate)
        .checked_mul(duration.as_nanos())
        .and_then(|value| value.checked_add(NANOS - 1))
        .ok_or_else(|| anyhow!("The recording is too large"))?;
    usize::try_from(scaled / NANOS).map_err(|_| anyhow!("The recording is too large"))
}

/// `samples` as a WAV, unless they hold no speech.
fn speech(samples: &[i16], rate: u32) -> Result<Option<Vec<u8>>> {
    if audible(samples, rate, SILENCE_THRESHOLD) {
        wav(samples, rate).map(Some)
    } else {
        Ok(None)
    }
}

/// Speech needs three consecutive 20 ms windows above the threshold; one
/// loud spike is not enough.
fn audible(samples: &[i16], rate: u32, threshold: i16) -> bool {
    let window = (rate.saturating_mul(20) / 1_000).max(1) as usize;
    let threshold = i64::from(threshold) * i64::from(threshold);
    let mut consecutive = 0;
    for chunk in samples.chunks(window) {
        let energy = chunk
            .iter()
            .map(|sample| i64::from(*sample) * i64::from(*sample))
            .sum::<i64>();
        consecutive = if energy / chunk.len() as i64 >= threshold {
            consecutive + 1
        } else {
            0
        };
        if consecutive >= 3 {
            return true;
        }
    }
    false
}

pub fn wav(samples: &[i16], rate: u32) -> Result<Vec<u8>> {
    samples
        .len()
        .checked_mul(2)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or_else(|| anyhow!("The recording is too large"))?;
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    Ok(vendetta_transcription::wav_file(rate, &bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings_are_valid_mono_wav() {
        let recording = wav(&[1, -2, 3], 24_000).unwrap();
        assert_eq!(&recording[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(recording[24..28].try_into().unwrap()),
            24_000
        );
        assert_eq!(recording.len(), 50);
        vendetta_transcription::Audio::from_bytes(wav(&[0; 480], 48_000).unwrap()).unwrap();
    }

    #[test]
    fn the_stand_in_tone_records_speech_for_as_long_as_it_runs() {
        let mut tone = Tone::default();
        assert!(tone.stop().is_err() && tone.level() == 0);
        tone.start().unwrap();
        assert!(tone.start().is_err() && tone.level() > 0);
        let started = tone.started.unwrap().0;
        tone.started = Some((started - MIN_DURATION, started - MIN_DURATION));
        let recording = tone.stop().unwrap().unwrap();
        // 350 ms at 24 kHz, 16-bit, after the 44-byte header.
        assert!(recording.len() >= 44 + 2 * 8_400, "{}", recording.len());
        assert_eq!(tone.level(), 0);
        tone.start().unwrap();
        assert!(tone.stop().unwrap_err().to_string().contains("too quickly"));
    }

    #[test]
    fn silence_and_spikes_are_not_speech() {
        assert!(!audible(&[0, 1, -31, 2, 0, 1], 100, 32));
        assert!(audible(&[-32; 6], 100, 32));
        let mut spike = vec![0; 2_400];
        spike[1_200] = i16::MAX;
        assert!(!audible(&spike, 24_000, 32));
    }

    #[test]
    fn frames_are_downmixed_and_levels_bounded() {
        let output = Mutex::new(Vec::new());
        let level = AtomicU16::new(0);
        append(
            &[1_000, -1_000, 2_000, 0],
            2,
            10,
            &output,
            &level,
            i32::from,
        );
        assert_eq!(*output.lock().unwrap(), vec![0, 1_000]);
        assert!(level.load(Ordering::Relaxed) > 0);
        assert_eq!(perceptual_level(&[0, 0]), 0);
        assert_eq!(perceptual_level(&[i16::MAX, i16::MIN]), 1000);
        assert!((490..=510).contains(&perceptual_level(&[8_192, -8_192])));
        assert_eq!(integer(0_u8), i32::from(i16::MIN));
        assert_eq!(integer(u16::MAX), i32::from(i16::MAX));
    }

    #[test]
    fn sample_capacity_rounds_up_and_rejects_overflow() {
        assert_eq!(
            maximum_samples(24_000, Duration::from_millis(1)).unwrap(),
            24
        );
        if usize::BITS < 128 {
            assert!(maximum_samples(u32::MAX, Duration::MAX).is_err());
        }
    }
}
