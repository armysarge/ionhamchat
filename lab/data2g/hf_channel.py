"""A continuous channel model for isolated modem audio labs."""

import math

import numpy as np


class HfChannel:
    """Two echoes, a drifting receiver offset, and an intermittent in-band tone."""

    def __init__(self, rate, seed, strength=1.0):
        self.rate = rate
        self.seed = seed
        self.strength = strength
        self.offset = 0
        self.phase = 0
        # Causal, windowed Hilbert transformer. Delay the real branch by the
        # same number of samples to align it with the quadrature branch.
        self.delay = round(63 * rate / 8000)
        k = np.arange(-self.delay, self.delay + 1)
        self.hilbert = np.zeros_like(k, dtype=float)
        odd = k % 2 != 0
        self.hilbert[odd] = 2 / (math.pi * k[odd])
        self.hilbert *= np.hamming(len(k))
        self.quadrature_tail = np.zeros(2 * self.delay)
        self.echoes = ((round(0.00125 * rate), 0.40 * strength), (round(0.003 * rate), -0.24 * strength))
        self.echo_tail = np.zeros(self.echoes[-1][0])

    def process(self, samples):
        t = (self.offset + np.arange(len(samples))) / self.rate
        # Different offsets, drift periods and tones on the two paths.
        centre, excursion, period, tone = (17, 9, 31, 1350) if self.seed == 2718 else (-13, 7, 39, 1650)
        drift = self.strength * (centre + excursion * np.sin(math.tau * t / period))
        phase = self.phase + np.cumsum((math.tau / self.rate) * drift)
        self.phase = phase[-1] % math.tau

        echo_input = np.concatenate((self.echo_tail, samples))
        origin = len(self.echo_tail)
        echo = sum(gain * echo_input[origin - delay:origin - delay + len(samples)]
                   for delay, gain in self.echoes)
        self.echo_tail = echo_input[-origin:]
        combined = np.concatenate((self.quadrature_tail, samples + echo))
        real = combined[self.delay:self.delay + len(samples)]
        quadrature = np.convolve(combined, self.hilbert, mode="valid")
        self.quadrature_tail = combined[-2 * self.delay:]
        desired = real * np.cos(phase) - quadrature * np.sin(phase)

        # Smooth on/off edges, about 40% duty cycle. The tone is independent
        # of the wanted signal and is present during idle audio too.
        cycle = (t + (0 if self.seed == 2718 else 1.7)) % 4
        edge = np.clip(np.minimum(cycle, 1.6 - cycle) / 0.10, 0, 1)
        envelope = 0.5 - 0.5 * np.cos(math.pi * edge)
        interference = 0.11 * self.strength * envelope * np.sin(math.tau * tone * t)
        self.offset += len(samples)
        return desired, interference, echo, float(drift.mean())


class HfPath:
    """Apply and measure one direction of the shared echo, drift and tone model."""

    def __init__(self, model):
        self.model = model
        self.active_blocks = 0
        self.drift_low = math.inf
        self.drift_high = -math.inf
        self.echo_peak = 0.0
        self.interference_peak = 0.0
        self.clipped_samples = 0

    def apply(self, audio, active):
        desired, interference, echo, drift = self.model.process(audio.astype(float) / 32768)
        if active:
            self.active_blocks += 1
            self.drift_low = min(self.drift_low, drift)
            self.drift_high = max(self.drift_high, drift)
            self.echo_peak = max(self.echo_peak, np.max(np.abs(echo)))
            self.interference_peak = max(self.interference_peak, np.max(np.abs(interference)))
        # Shared headroom preserves the ratio of interference to wanted audio.
        mixed = np.rint(16384 * (desired + interference))
        self.clipped_samples += int(np.count_nonzero((mixed < -32768) | (mixed > 32767)))
        return np.clip(mixed, -32768, 32767).astype("<i2")

    def report(self):
        return dict(active_blocks=self.active_blocks,
                    drift_low_hz=self.drift_low if self.active_blocks else None,
                    drift_high_hz=self.drift_high if self.active_blocks else None,
                    echo_peak=self.echo_peak, interference_peak=self.interference_peak,
                    clipped_samples=self.clipped_samples)
