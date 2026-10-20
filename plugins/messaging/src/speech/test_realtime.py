"""Offline behavior smoke: real local ICE/DTLS/SRTP/Opus and SCTP.

Run: /path/to/venv/bin/python -I src/speech/test_realtime.py
No provider requests, credentials, microphones or user agents are used.
"""
import array
import asyncio
from fractions import Fraction
import importlib.util
import json
import math
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("muxscope_speech", Path(__file__).with_name("realtime.py"))
speech = importlib.util.module_from_spec(spec)
spec.loader.exec_module(speech)


class ProtocolTests(unittest.IsolatedAsyncioTestCase):
    async def test_complete_audio_does_not_wait_for_continuous_silence(self):
        capture = speech.Capture()
        capture.append(b"\x01\x02")
        capture.event(json.dumps({"type": "turn.done", "turn": {"role": "assistant", "transcript": "A complete final."}}))
        async def silence():
            while True:
                capture.append(bytes(960))
                await asyncio.sleep(0.02)
        task = asyncio.create_task(silence())
        try:
            result = await asyncio.wait_for(capture.finish(), 2)
            self.assertEqual(result[:2], b"\x01\x02")
        finally:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)

    async def test_completion_can_arrive_before_first_rtp_frame(self):
        capture = speech.Capture()
        capture.event('{"type":"turn.done","turn":{"role":"assistant","transcript":"Complete answer."}}')
        # SCTP controls and RTP audio have independent transport ordering.
        await asyncio.sleep(0.02)
        capture.append(b"\x01\x02")
        self.assertEqual(await asyncio.wait_for(capture.finish(), 2), b"\x01\x02")

    async def test_partial_audio_never_succeeds_without_completion(self):
        capture = speech.Capture()
        capture.append(b"\x01\x02")
        capture.event('{"type":"output_audio_buffer.stopped"}')
        with self.assertRaises(TimeoutError):
            await asyncio.wait_for(capture.finish(), 0.05)

    async def test_provider_errors_and_delegations_discard_partial_audio(self):
        for kind in ["error", "delegation.created", "response.cancelled", "output_audio_buffer.cleared"]:
            capture = speech.Capture()
            capture.append(b"\x01\x02")
            capture.event(json.dumps({"type": kind, "error": "private provider detail"}))
            with self.assertRaisesRegex(ValueError, "^speech protocol failed$"):
                await capture.finish()

    async def test_audio_and_event_boundaries_fail_closed(self):
        capture = speech.Capture()
        capture.append(bytes(speech.MAX_PCM))
        self.assertIsNone(capture.error)
        capture.append(bytes(2))
        self.assertIsNotNone(capture.error)
        for data in ["{", "[]", "x" * (speech.MAX_EVENT + 1)]:
            capture = speech.Capture()
            capture.event(data)
            with self.assertRaises(ValueError):
                await capture.finish()
        capture = speech.Capture()
        capture.event('{"type":"turn.done","turn":{"role":"assistant","transcript":"premature"}}')
        with self.assertRaises(ValueError):
            await capture.finish()

    async def test_unicode_text_limit_counts_bytes_not_characters(self):
        with self.assertRaises(ValueError):
            speech.session_config({"text": "λ" * (speech.MAX_TEXT // 2 + 1), "voice": "cove"})

    async def test_actual_local_webrtc_audio_and_completion(self):
        from aiortc import AudioStreamTrack, RTCConfiguration, RTCPeerConnection, RTCSessionDescription
        from av import AudioFrame

        class Tone(AudioStreamTrack):
            def __init__(self):
                super().__init__()
                self.samples = 0
                self.started = None

            async def recv(self):
                loop = asyncio.get_running_loop()
                if self.started is None:
                    self.started = loop.time()
                await asyncio.sleep(max(0, self.started + self.samples / 48000 - loop.time()))
                values = array.array("h", [
                    int(7000 * math.sin(2 * math.pi * 440 * (self.samples + i) / 48000))
                    if self.samples < 24000 else 0 for i in range(960)
                ])
                frame = AudioFrame(format="s16", layout="mono", samples=960)
                frame.planes[0].update(values.tobytes())
                frame.sample_rate = 48000
                frame.time_base = Fraction(1, 48000)
                frame.pts = self.samples
                self.samples += 960
                return frame

        peer = RTCPeerConnection(RTCConfiguration(iceServers=[]))
        peer.addTrack(Tone())
        tasks = []
        request = {"text": "Synthetic complete answer.", "voice": "cove", "timeout_seconds": 10}

        @peer.on("datachannel")
        def channel_ready(channel):
            async def complete():
                while channel.readyState != "open":
                    await asyncio.sleep(0.01)
                await asyncio.sleep(1.0)
                # Subscription AVAS turn.done; no generic response.done or
                # optional output_audio_buffer.stopped is needed for success.
                channel.send(json.dumps({"type": "turn.done", "turn": {
                    "role": "assistant", "transcript": request["text"],
                }}))
            tasks.append(asyncio.create_task(complete()))

        async def exchange(sdp, session):
            self.assertEqual(session["model"], "gpt-live-1-codex")
            self.assertFalse(session["delegation"]["ack_filler"])
            await peer.setRemoteDescription(RTCSessionDescription(sdp=sdp, type="offer"))
            await peer.setLocalDescription(await peer.createAnswer())
            return peer.localDescription.sdp

        try:
            pcm = await speech.render(request, exchange=exchange)
            samples = array.array("h")
            samples.frombytes(pcm)
            # Opus is lossy: verify actual decoded signal, duration and finite
            # tail, not a brittle sample-for-sample codec implementation detail.
            self.assertGreater(max(abs(value) for value in samples), 1000)
            self.assertGreater(len(samples), 24000)
            self.assertLess(len(samples), 3 * 24000)
            self.assertLess(max(abs(value) for value in samples[-2400:]), 100)
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            await peer.close()


if __name__ == "__main__":
    unittest.main(verbosity=2)
