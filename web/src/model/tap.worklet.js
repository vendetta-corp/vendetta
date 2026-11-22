// The microphone tap: each block of samples goes to the page, for levels, WAV, and voice detection.
// A file on the page's own origin, as its policy loads worklets from nowhere else.
class Tap extends AudioWorkletProcessor {
  process(inputs) {
    const input = inputs[0];
    if (input && input[0]) this.port.postMessage(input[0].slice(0));
    return true;
  }
}
registerProcessor("vendetta-tap", Tap);
