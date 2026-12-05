// ElevenLabs' agent WebSocket through `@elevenlabs/client`: microphone capture with echo
// cancellation, 16 kHz PCM out, playback flushed on barge-in. Loaded when a call starts.
// The worklets and resampler are served from this origin, which the page's policy allows.
import rawAudioProcessor from "@elevenlabs/client/worklets/rawAudioProcessor.js?url&no-inline";
import audioConcatProcessor from "@elevenlabs/client/worklets/audioConcatProcessor.js?url&no-inline";
import libsamplerate from "@alexanderolsen/libsamplerate-js/dist/libsamplerate.worklet.js?url";
import type { Connector, Socket } from "./elevenlabs";

export const connectElevenLabs: Connector = async (url, events) => {
  const { VoiceConversation } = await import("@elevenlabs/client");
  const conversation = await VoiceConversation.startSession({
    signedUrl: url,
    connectionType: "websocket",
    workletPaths: { rawAudioProcessor, audioConcatProcessor },
    libsampleratePath: libsamplerate,
    onModeChange: ({ mode }) => events.speaking(mode === "speaking"),
    onInterruption: () => events.interrupted(),
    onMessage: ({ source, message }) => events.transcript(source === "user" ? "owner" : "voice", message),
    onDisconnect: () => events.closed(),
  });
  const socket: Socket = {
    sendUserMessage: (text) => conversation.sendUserMessage(text),
    setMicMuted: (muted) => conversation.setMicMuted(muted),
    inputLevel: () => conversation.getInputVolume(),
    outputLevel: () => conversation.getOutputVolume(),
    end: () => conversation.endSession(),
  };
  return socket;
};
