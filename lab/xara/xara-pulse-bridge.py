"""Cross two isolated PipeWire loopbacks through the IONOS audio pipe."""

import argparse
import array
from contextlib import ExitStack
import json
from pathlib import Path
import re
import subprocess
import sys

RATE = 48000
BLOCK = RATE // 50


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("engine", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--snr", type=float)
    parser.add_argument("--peaks", type=float, nargs=2)
    parser.add_argument("--fading", choices=("MPG", "MPM", "MPP", "MPD"), default="MPM")
    parser.add_argument("--hf-strength", type=float, help="Apply echoes, frequency drift and intermittent tones")
    args = parser.parse_args()
    if args.snr is not None and (not args.peaks or any(not 0 < peak <= 1 for peak in args.peaks)):
        parser.error("--snr requires two transmit peaks in (0, 1] from the clean run")
    hf_paths = []
    if args.hf_strength is not None:
        if not 0 < args.hf_strength <= 1 or args.snr is not None:
            parser.error("--hf-strength requires a value in (0, 1] and no --snr")
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "data2g"))
        import numpy as np
        from hf_channel import HfChannel, HfPath
        hf_paths = [HfPath(HfChannel(RATE, seed, args.hf_strength)) for seed in (2718, 3141)]

    out = args.output
    mode = "WGN" if args.snr is None else args.fading
    engine_args = [str(args.engine), "--mode", mode, "--paths", "2", "--seed", "4243", "--block", str(BLOCK)]
    if args.snr is not None:
        engine_args.extend(["--snr", str(args.snr), "--peak-a", str(args.peaks[0]), "--peak-b", str(args.peaks[1])])
    settings = ["--raw", "--format=s16le", f"--rate={RATE}", "--channels=1", "--latency-msec=30"]
    peaks = [0, 0]
    blocks = 0
    with ExitStack() as resources:
        def launch(command, name, **pipes):
            log = resources.enter_context((out / f"{name}.log").open("wb"))
            proc = subprocess.Popen(command, stderr=log, **pipes)
            resources.callback(proc.wait)
            resources.callback(proc.terminate)
            return proc

        capture = [launch(["parec", "-d", f"xara_tx_{side}.monitor", *settings], f"capture-{side}",
                          stdout=subprocess.PIPE) for side in "ab"]
        render = [launch(["pacat", "-d", f"xara_rx_{side}", *settings], f"render-{side}",
                         stdin=subprocess.PIPE) for side in "ab"]
        with (out / "ionos.log").open("wb") as log:
            engine = subprocess.Popen(engine_args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
            try:
                while not (out / "stop").exists():
                    tx = [source.stdout.read(2 * BLOCK) for source in capture]
                    if any(len(samples) != 2 * BLOCK for samples in tx):
                        raise RuntimeError("Short read from PipeWire capture")
                    levels = [max(map(abs, array.array("h", samples))) for samples in tx]
                    peaks = [max(old, new) for old, new in zip(peaks, levels)]
                    if hf_paths:
                        tx = [path.apply(np.frombuffer(samples, dtype="<i2"), level > 500).tobytes()
                              for path, samples, level in zip(hf_paths, tx, levels)]
                    engine.stdin.write(bytes(level > 500 for level in levels) + b"".join(tx))
                    engine.stdin.flush()
                    rx = engine.stdout.read(4 * BLOCK)
                    if len(rx) != 4 * BLOCK:
                        raise RuntimeError("Short read from IONOS")
                    for i, receiver in enumerate(render):
                        receiver.stdin.write(rx[i * 2 * BLOCK:(i + 1) * 2 * BLOCK])
                        receiver.stdin.flush()
                    blocks += 1
                    if blocks == 30:
                        (out / "ready").touch()
            finally:
                engine.stdin.close()
                engine.wait(timeout=5)
            if engine.returncode or any(peak == 0 for peak in peaks):
                raise RuntimeError("Simulator failed or a transmitter produced no audio")
    transcript = (out / "ionos.log").read_text(encoding="utf-8")
    stats = re.search(r"^BLOCKS (\d+) \([^)]+\), clipped (\d+)$", transcript, re.MULTILINE)
    if not stats or int(stats[1]) != blocks or int(stats[2]):
        raise RuntimeError("IONOS block counts differ or the simulator clipped samples")
    report = {"mode": mode, "snr_db": args.snr, "seed": 4243, "sample_rate": RATE, "blocks": blocks,
              "peak_a": peaks[0] / 32768, "peak_b": peaks[1] / 32768,
              "reference_peaks": args.peaks, "clipped_samples": int(stats[2])}
    if hf_paths:
        paths = [path.report() for path in hf_paths]
        if any(not p["active_blocks"] or not p["echo_peak"] or not p["interference_peak"] or
               p["clipped_samples"] or p["drift_low_hz"] >= p["drift_high_hz"] for p in paths):
            raise RuntimeError(f"Invalid HF path measurements: {paths}")
        report.update(mode="HF", hf_strength=args.hf_strength, hf_paths=paths)
    (out / "audio.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
