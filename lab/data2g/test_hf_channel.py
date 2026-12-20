"""Check the HF lab model independently of Data2G."""
import unittest

import numpy as np

from hf_channel import HfChannel


class HfChannelTest(unittest.TestCase):
    rate = 8000

    def test_delayed_echoes(self):
        path = HfChannel(self.rate, 2718)
        impulse = np.zeros(800)
        impulse[0] = 1
        _, _, echo, _ = path.process(impulse)
        np.testing.assert_array_equal(np.flatnonzero(echo), [10, 24])
        np.testing.assert_allclose(echo[[10, 24]], [0.40, -0.24])

    def test_frequency_translation_in_both_directions(self):
        for rate in (self.rate, 48000):
            t = np.arange(rate) / rate
            sine = np.sin(2 * np.pi * 1000 * t)
            for seed, expected in [(2718, 1018), (3141, 988)]:
                for strength in (1.0, 0.4):
                    with self.subTest(rate=rate, seed=seed, strength=strength):
                        output, _, _, _ = HfChannel(rate, seed, strength).process(sine)
                        peak = np.argmax(np.abs(np.fft.rfft(output * np.hanning(len(output)))))
                        self.assertLessEqual(abs(peak - (1000 + strength * (expected - 1000))), 1)

    def test_continuity_and_independent_interference(self):
        source = np.random.default_rng(77).standard_normal(3200)
        whole = HfChannel(self.rate, 3141).process(source)
        path = HfChannel(self.rate, 3141)
        pieces = [path.process(block) for block in np.split(source, 4)]
        for index in range(3):
            np.testing.assert_allclose(np.concatenate([p[index] for p in pieces]), whole[index], atol=1e-10)
        _, tone, echo, _ = HfChannel(self.rate, 2718).process(np.zeros(4 * self.rate))
        self.assertTrue(np.any(tone[:self.rate] != 0))
        self.assertTrue(np.all(tone[2 * self.rate:] == 0))
        self.assertTrue(np.all(echo == 0))


if __name__ == "__main__":
    unittest.main()
