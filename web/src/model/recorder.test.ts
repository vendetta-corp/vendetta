import { describe, expect, it } from "vitest";
import { COMPRESSED_FORMATS, WavWriter, compressedFormat } from "./recorder";

describe("recording formats", () => {
  it("prefers WebM/Opus, then MP4, then Ogg/Opus, and else none, for WAV", () => {
    expect(compressedFormat(() => true)?.mime).toBe("audio/webm;codecs=opus");
    expect(compressedFormat((m) => m !== COMPRESSED_FORMATS[0].mime)?.fileName).toBe("voice.m4a");
    expect(compressedFormat((m) => m.startsWith("audio/ogg"))?.fileName).toBe("voice.ogg");
    expect(compressedFormat(() => false)).toBeUndefined();
  });

  it("writes 16 kHz WAV as audio arrives, averaging each output sample's sources across chunks", async () => {
    const wav = new WavWriter(3);
    wav.push(new Float32Array([0.5, 0.5]));
    wav.push(new Float32Array([0.5, -0.25, -0.25, -0.25, 1]));
    expect(wav.bytes).toBe(44 + 2 * 2);
    const bytes = new DataView(await wav.blob().arrayBuffer());
    expect(String.fromCharCode(...new Uint8Array(bytes.buffer, 0, 4))).toBe("RIFF");
    expect(bytes.getUint32(24, true)).toBe(16000);
    expect(bytes.getUint32(40, true)).toBe(4);
    expect(bytes.getInt16(44, true)).toBe(Math.floor(0.5 * 0x7fff));
    expect(bytes.getInt16(46, true)).toBe(-0.25 * 0x8000);
  });
});
