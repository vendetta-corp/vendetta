#!/usr/bin/env python3
"""Writes the app's alert sounds, App/Resources/Sounds/alert-*.wav.

Agents' alerts play one of these, in the app and as the push's sound, so they
are bundled under the names the server's push uses. Each is 16-bit mono PCM,
at most two seconds, from calm (ping) to insistent (alarm). The output is
deterministic: rerunning writes the same files.

Usage: python3 scripts/make-alert-sounds.py
"""

import math
import pathlib
import struct
import wave

RATE = 44_100
OUT = pathlib.Path(__file__).resolve().parent.parent / "App" / "Resources" / "Sounds"


def tone(samples, start, freq, length, partials, decay, attack=0.004, gain=1.0):
    """Adds a struck tone: `partials` are (ratio, amplitude, decay factor)."""
    first = int(start * RATE)
    count = int(length * RATE)
    for index in range(count):
        if first + index >= len(samples):
            break
        t = index / RATE
        envelope = min(1.0, t / attack) if attack > 0 else 1.0
        value = 0.0
        for ratio, amplitude, factor in partials:
            value += amplitude * math.exp(-t / (decay * factor)) * math.sin(2 * math.pi * freq * ratio * t)
        samples[first + index] += gain * envelope * value


def beep(samples, start, freq, length, gain=1.0):
    """Adds a bright beep with soft edges: odd harmonics, like a square wave rounded off."""
    first = int(start * RATE)
    count = int(length * RATE)
    edge = int(0.006 * RATE)
    for index in range(count):
        t = index / RATE
        envelope = min(1.0, index / edge, (count - index) / edge)
        value = sum(math.sin(2 * math.pi * freq * k * t) / k for k in (1, 3, 5))
        samples[first + index] += gain * envelope * value


def write(name, samples, peak_db):
    # A short fade keeps the end from clicking.
    fade = int(0.03 * RATE)
    for index in range(fade):
        samples[-1 - index] *= index / fade
    peak = max(abs(value) for value in samples) or 1.0
    scale = 10 ** (peak_db / 20) / peak
    OUT.mkdir(parents=True, exist_ok=True)
    with wave.open(str(OUT / f"alert-{name}.wav"), "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(b"".join(struct.pack("<h", round(value * scale * 32767)) for value in samples))
    print(f"alert-{name}.wav: {len(samples) / RATE:.2f} s")


def ping():
    """One bright, gentle ping."""
    samples = [0.0] * int(0.8 * RATE)
    tone(samples, 0.0, 1318.5, 0.8, [(1, 1.0, 1.0), (2, 0.18, 0.5), (3.01, 0.05, 0.3)], decay=0.2)
    return samples


def chime():
    """Three rising notes, like a doorbell's chime."""
    samples = [0.0] * int(1.4 * RATE)
    for step, freq in enumerate((1046.5, 1318.5, 1568.0)):
        tone(samples, step * 0.17, freq, 1.4 - step * 0.17, [(1, 1.0, 1.0), (2, 0.3, 0.6), (3, 0.08, 0.4)], decay=0.32)
    return samples


def bell():
    """A desk bell struck twice: inharmonic partials that ring on."""
    samples = [0.0] * int(1.9 * RATE)
    partials = [(0.5, 0.25, 1.4), (1, 1.0, 1.0), (1.19, 0.35, 0.8), (1.51, 0.3, 0.6), (2.0, 0.45, 0.5), (2.66, 0.2, 0.35), (3.01, 0.15, 0.3)]
    for start in (0.0, 0.62):
        tone(samples, start, 880.0, 1.9 - start, partials, decay=0.45, attack=0.002, gain=1.0 if start == 0 else 0.85)
    return samples


def alarm():
    """Four quick bursts of three high beeps, alternating pitch: the most insistent."""
    samples = [0.0] * int(2.0 * RATE)
    for group in range(4):
        for index in range(3):
            start = group * 0.5 + index * 0.12
            beep(samples, start, 2093.0 if (group + index) % 2 == 0 else 1760.0, 0.08)
    return samples


if __name__ == "__main__":
    write("ping", ping(), -1.0)
    write("chime", chime(), -1.0)
    write("bell", bell(), -1.0)
    write("alarm", alarm(), -0.5)
