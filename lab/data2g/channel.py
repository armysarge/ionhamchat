"""Real-time 8 kHz mono float32 audio path with additive noise and flat fading."""
from array import array
import math
import os
import random
import sys

# Noise RMS relative to the host's float samples, maximum fade depth in dB.
PROFILES = {
    "noise": (0.18, 0),
    "fading": (0.15, 8),
    "weak": (0.25, 10),
    "deep": (0.38, 12),
    "hf": (0.10, 6),
}
RATE = 8000
BLOCK = 800


def relay(source, sink, seed, period):
    channel = os.environ["CHANNEL"]
    noise_rms, depth = PROFILES[channel]
    hf = None
    if channel == "hf":
        from hf_channel import HfChannel
        hf = HfChannel(RATE, seed)
    rng = random.Random(seed)
    phase = rng.random() * math.tau
    step = math.tau / (RATE * period)
    # Open both FIFOs without waiting for the other host to finish startup.
    with open(source, "r+b", buffering=0) as tx, open(sink, "r+b", buffering=0) as rx:
        print("seconds,tx_rms,faded_rms,noise_rms,fade_db,wanted_rms,echo_rms,tone_rms,drift_hz", flush=True)
        offset = 0
        while True:
            raw = bytearray()
            while len(raw) < BLOCK * 4:
                raw.extend(tx.read(BLOCK * 4 - len(raw)))
            samples = array("f", raw)
            signal = faded = noise = 0.0
            faded_samples, noise_samples = [], []
            for i, x in enumerate(samples):
                loss = depth * (1 - math.cos(phase + (offset + i) * step)) / 2
                y = x * 10 ** (-loss / 20)
                n = rng.gauss(0, noise_rms)
                # Common headroom for signal and noise. No AGC or silence gate.
                samples[i] = (y + n) * 0.25
                if hf is not None:
                    faded_samples.append(y)
                    noise_samples.append(n)
                signal += x*x
                faded += y*y
                noise += n*n
            wanted_rms, echo_rms, tone_rms, drift = math.sqrt(faded / BLOCK), 0.0, 0.0, 0.0
            if hf is not None:
                desired, tone, echo, drift = hf.process(faded_samples)
                samples = array("f", (desired + tone + noise_samples) * 0.25)
                wanted_rms, echo_rms, tone_rms = (math.sqrt((v * v).mean()) for v in (desired, echo, tone))
            if rx.write(samples) != len(raw):
                raise IOError("short audio write")
            powers = (math.sqrt(v / BLOCK) for v in (signal, faded, noise))
            print(f"{offset/RATE:.1f}", *(f"{r:.7f}" for r in powers), f"{loss:.3f}", f"{wanted_rms:.7f}", f"{echo_rms:.7f}",
                  f"{tone_rms:.7f}", f"{drift:.5f}", sep=",", flush=True)
            offset += BLOCK


if __name__ == "__main__":
    relay(sys.argv[1], sys.argv[2], int(sys.argv[3]), float(sys.argv[4]))
