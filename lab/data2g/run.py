"""Run two unprivileged Data2G hosts with crossed audio, then test IonHamChat."""
import argparse
import csv
import hashlib
import math
import statistics
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import urllib.request

from channel import PROFILES

LAB = Path(__file__).resolve().parent
ROOT = LAB.parents[1]
OUTPUT = ROOT / "target" / "data2g-lab"
URL = "https://github.com/arodland/Data2G/releases/download/v0.6.2/data2g-0.6.2-linux-x86_64.tar.gz"
DIGEST = "ad83625ba03d77f605b7b4b2ff51f9a8605592d53cf81ab08e65c73603875897"
IMAGE = "ionhamchat-data2g-lab:0.6.2"
CALLS = ("K1ABC", "W2XYZ")


def build():
    archive = OUTPUT / "data2g.tar.gz"
    if not archive.exists():
        urllib.request.urlretrieve(URL, archive)
    with archive.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
        if digest.hexdigest() != DIGEST:
            raise ValueError(f"Data2G checksum mismatch, replace {archive}")
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        for name in ("Dockerfile", "hosts.sh", "channel.py", "hf_channel.py"):
            shutil.copyfile(LAB / name, Path(tmp) / name)
        shutil.copyfile(archive, Path(tmp) / archive.name)
        subprocess.run(["docker", "build", "--platform=linux/amd64", "-t", IMAGE, tmp], check=True)


def ready(container):
    # A TCP readiness probe would take over the host connection.
    for _ in range(60):
        if all(subprocess.run(["docker", "exec", container, "grep", "-q", "commands on",
                               f"/tmp/{call}.log"], stderr=subprocess.DEVNULL).returncode == 0
               for call in CALLS):
            return
        time.sleep(0.5)
    raise RuntimeError(f"Data2G failed to start. Inspect {OUTPUT}")


def describe_audio(path, channel):
    """Report injected SNR across active 100 ms blocks, including retries."""
    with path.open() as stream:
        blocks = list(csv.DictReader(stream))
    active = [r for r in blocks if float(r["tx_rms"]) >= 0.01]
    if len(active) < 2:
        raise RuntimeError(f"Insufficient transmit audio in {path}")
    # Catch a bypassed channel or an old trace before declaring a pass.
    expected_noise, depth = PROFILES[channel]
    measured = math.sqrt(statistics.mean(float(r["noise_rms"]) ** 2 for r in blocks))
    loss = [20 * math.log10(float(r["tx_rms"]) / float(r["faded_rms"])) for r in active]
    if not math.isclose(measured, expected_noise, rel_tol=0.01) or abs(max(loss) - depth) > 0.25:
        raise RuntimeError(f"Channel mismatch in {path}: noise {measured:.3f}, peak fade {max(loss):.2f} dB")
    if channel == "hf":
        drift = [float(r["drift_hz"]) for r in active]
        echo = [float(r["echo_rms"]) for r in active]
        tone = [float(r["tone_rms"]) for r in blocks]
        if max(drift) - min(drift) < 5 or max(echo) < 0.01 or max(tone) < 0.07 or min(tone) > 0.001:
            raise RuntimeError(f"Missing HF channel effects in {path}")
        snr = [20 * math.log10(float(r["wanted_rms"]) /
               math.hypot(float(r["noise_rms"]), float(r["tone_rms"]))) for r in active]
        print(f"{path.stem}: drift {min(drift):+.1f} to {max(drift):+.1f} Hz; "
              f"median echo RMS {statistics.median(echo):.3f}; peak interference RMS {max(tone):.3f}")
    else:
        snr = [20 * math.log10(float(r["faded_rms"]) / float(r["noise_rms"])) for r in active]
    p = statistics.quantiles(snr, n=10, method="inclusive")
    metric = "SINR" if channel == "hf" else "SNR"
    return (f"{path.stem}: {len(active)} active blocks, full-band {metric} (dB) "
            f"p10 {p[0]:.1f}, median {statistics.median(snr):.1f}, p90 {p[-1]:.1f}")


TEST_CASES = {
    "chat": ("data2g_audio_loopback", b"Receipt ", 4, 2),
    "files": ("data2g_file_audio_loopback", b"File verified and acknowledged: ", 2, 2),
    "resume": ("data2g_resume_audio_loopback", b"Resumed file verified and acknowledged: ", 1, 1),
    "resume-reverse": ("data2g_reverse_resume_audio_loopback", b"Resumed file verified and acknowledged: ", 1, 1),
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--channel", choices=["clean", *PROFILES], default="clean")
    parser.add_argument("--test", choices=[*TEST_CASES, "suite"], default="chat")
    args = parser.parse_args()
    cases = list(TEST_CASES) if args.test == "suite" else [args.test]
    OUTPUT.mkdir(parents=True, exist_ok=True)
    build()
    failures = []
    for case in cases:
        print(f"Running {case} over {args.channel} audio", flush=True)
        try:
            run_case(args.channel, case)
        except (RuntimeError, subprocess.SubprocessError, OSError) as err:
            print(f"{case}: {err}", flush=True)
            failures.append(case)
    if failures:
        raise SystemExit(f"Failed cases: {', '.join(failures)}")


def run_case(channel, case):
    test_name, expected_record, expected_count, finished_calls = TEST_CASES[case]
    results = OUTPUT / (channel if case == "chat" else f"{case}-{channel}")
    results.mkdir(parents=True, exist_ok=True)
    container = subprocess.check_output([
        "docker", "run", "-d", "--platform=linux/amd64", "--cap-drop=ALL",
        "-e", f"CHANNEL={channel}", "-p", "127.0.0.1:18300-18301:18300-18301",
        "-p", "127.0.0.1:18400-18401:18400-18401", IMAGE,
    ], text=True).strip()
    try:
        ready(container)
        log = results / f"{case}.log"
        with log.open("wb") as stream:
            test = subprocess.run([
                "cargo", "test", "-p", "mc-core", "--features", "sim", "--test", "chat",
                f"data2g::{test_name}", "--", "--exact", "--ignored", "--nocapture",
            ], cwd=ROOT, env={**os.environ, "ION_DATA2G_LAB": "isolated-audio"},
                stdout=stream, stderr=subprocess.STDOUT, timeout=600)
        output = log.read_bytes()
        print(output.decode("utf-8", errors="replace"))
        if test.returncode or output.count(expected_record) != expected_count or output.count(b"Both stations listening again") != finished_calls:
            raise RuntimeError(f"Incomplete Data2G test. Inspect {results}")
    finally:
        files = [f"{call}.log" for call in CALLS]
        if channel != "clean":
            files.extend(["ab.csv", "ba.csv"])
        try:
            for name in files:
                subprocess.run(["docker", "cp", f"{container}:/tmp/{name}", str(results)], check=True)
        finally:
            subprocess.run(["docker", "rm", "-f", container], check=True)
    if channel != "clean":
        for direction in ("ab", "ba"):
            print(describe_audio(results / f"{direction}.csv", channel))


if __name__ == "__main__":
    main()
