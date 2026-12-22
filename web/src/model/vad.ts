// Voice activity detection on this device: Silero VAD (src/model/vad/) on
// onnxruntime's WebAssembly backend, loaded only when voice mode starts, and
// the turn-taking that reads its speech probabilities.
import * as kit from "../kit/rust";
import type * as Ort from "onnxruntime-web";

/** Silero's rate and frame: 32 ms. */
export const VAD_RATE = 16000;
export const VAD_FRAME = 512;
const CONTEXT = 64;

/** One Silero v5 session, fed 512-sample frames in order. */
export class Silero {
  private state: Ort.Tensor;
  private context = new Float32Array(CONTEXT);
  private readonly sr: Ort.Tensor;

  constructor(
    private readonly ort: typeof Ort,
    private readonly session: Ort.InferenceSession,
  ) {
    this.state = Silero.zero(ort);
    this.sr = new ort.Tensor("int64", BigInt64Array.from([BigInt(VAD_RATE)]), []);
  }

  private static zero(ort: typeof Ort): Ort.Tensor {
    return new ort.Tensor("float32", new Float32Array(2 * 128), [2, 1, 128]);
  }

  reset() {
    this.state = Silero.zero(this.ort);
    this.context = new Float32Array(CONTEXT);
  }

  /** The probability that `frame` (512 samples at 16 kHz) is speech. */
  async speech(frame: Float32Array): Promise<number> {
    // The tail of the frame before, as silero-vad's own wrapper carries it, so an onset across frames is seen whole.
    const input = new Float32Array(CONTEXT + frame.length);
    input.set(this.context);
    input.set(frame, CONTEXT);
    this.context = frame.slice(-CONTEXT);
    const out = await this.session.run({ input: new this.ort.Tensor("float32", input, [1, input.length]), state: this.state, sr: this.sr });
    this.state = out.stateN;
    return (out.output.data as Float32Array)[0];
  }
}

let loading: Promise<Silero> | undefined;

/** The page's Silero, loaded once from this origin: the runtime and the model come with the client, never from elsewhere. */
export function loadSilero(): Promise<Silero> {
  loading ??= (async () => {
    const [ort, wasm, model] = await Promise.all([
      import("onnxruntime-web/wasm"),
      import("onnxruntime-web/ort-wasm-simd-threaded.wasm?url").then((m) => m.default),
      import("./vad/silero_vad_v5.onnx?url").then((m) => m.default),
    ]);
    // One thread on this page: no worker, and no cross-origin isolation needed.
    ort.env.wasm.numThreads = 1;
    ort.env.wasm.proxy = false;
    ort.env.wasm.wasmPaths = { wasm };
    const session = await ort.InferenceSession.create(model, { executionProviders: ["wasm"] });
    return new Silero(ort as unknown as typeof Ort, session);
  })();
  loading.catch(() => (loading = undefined));
  return loading;
}

/**
 * Turn-taking from speech probabilities, frame by frame: a turn starts once
 * speech has gone on for `minSpeech`, so a click or a cough starts nothing and
 * noise, which Silero does not take for speech, never does; it ends `endAfter`
 * seconds after the last frame of speech. Fed on after its end, it hears
 * speech that goes on as "heard" again, and ends again.
 */
export class SpeechGate {
  static readonly speech = 0.5;
  static readonly quiet = 0.35;
  static readonly minSpeech = 0.2;
  static readonly endAfter = 0.8;
  /** Where the speech that started the turn began, in seconds. */
  onset?: number;
  heard = false;
  /** It ended, and no speech came since. */
  paused = false;
  lastSpeech?: number;
  private run = 0;
  private runStart?: number;

  /** One frame's probability ending at `time` seconds, the frame `length` seconds long. */
  feed(probability: number, time: number, length = VAD_FRAME / VAD_RATE): "heard" | "ended" | undefined {
    if (probability >= SpeechGate.speech) {
      this.runStart ??= time - length;
      this.run += length;
      this.lastSpeech = time;
      if ((!this.heard || this.paused) && this.run >= SpeechGate.minSpeech) {
        this.paused = false;
        if (!this.heard) this.onset = this.runStart;
        this.heard = true;
        return "heard";
      }
      return undefined;
    }
    if (probability >= SpeechGate.quiet) {
      // Between the thresholds: speech goes on, as at the soft end of a word.
      if (this.heard) this.lastSpeech = time;
      return undefined;
    }
    if (!this.heard || this.paused) {
      // A short burst that stopped: not yet a turn.
      if (this.lastSpeech !== undefined && time - this.lastSpeech > 0.3) {
        this.run = 0;
        this.runStart = undefined;
      }
      return undefined;
    }
    if (time - (this.lastSpeech ?? time) < SpeechGate.endAfter) return undefined;
    this.paused = true;
    this.run = 0;
    this.runStart = undefined;
    return "ended";
  }
}

/** Downsamples a stream to 16 kHz by averaging the source samples in each output sample, a simple low-pass, and hands out 512-sample frames. */
export class Frames {
  private sum = 0;
  private count = 0;
  private read = 0;
  private written = 0;
  private boundary: number;
  private frame = new Float32Array(VAD_FRAME);
  private filled = 0;

  constructor(private readonly ratio: number) {
    this.boundary = Math.floor(ratio);
  }

  /** Each whole frame the input completes. */
  push(input: Float32Array, frame: (samples: Float32Array) => void) {
    for (let i = 0; i < input.length; i++) {
      this.sum += input[i];
      this.count++;
      this.read++;
      while (this.read >= this.boundary) {
        this.frame[this.filled++] = this.count ? this.sum / this.count : 0;
        this.sum = 0;
        this.count = 0;
        this.written++;
        this.boundary = Math.floor((this.written + 1) * this.ratio);
        if (this.filled === VAD_FRAME) {
          frame(this.frame.slice());
          this.filled = 0;
        }
      }
    }
  }
}

/** 0 at -50 dB, 1 at 0 dB, for the orb. */
export function frameLevel(samples: Float32Array): number {
  return kit.frameLevel(samples);
}
