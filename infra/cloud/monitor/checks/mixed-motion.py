#!/usr/bin/env python3
"""Regression for repeated video recovery during mixed 1080p desktop motion.

Run with a built zuse-capture path. Requires Xvfb, cc and X11 development headers.
The test owns a separate display and never sends input to the user's desktop.
"""
import argparse
from collections import Counter
import os
from pathlib import Path
import select
import struct
import subprocess
import tempfile
import time


def exact(pipe, length):
    data = bytearray()
    deadline = time.monotonic() + 5
    while len(data) < length:
        timeout = deadline - time.monotonic()
        if timeout <= 0 or not select.select([pipe], [], [], timeout)[0]:
            raise AssertionError("Capture stalled")
        chunk = os.read(pipe.fileno(), length - len(data))
        if not chunk:
            raise AssertionError("Capture ended")
        data.extend(chunk)
    return data


def packet(pipe):
    flags, _ = struct.unpack("<IQ", exact(pipe, 12))
    length = flags & 0x3fffffff
    assert 0 < length <= 8 * 1024 * 1024, "Invalid frame length"
    exact(pipe, length)
    return flags, length


def packet_kind(flags):
    if flags & 0x80000000:
        return "recovery" if flags & 0x40000000 else "idr"
    return "raster" if flags & 0x40000000 else "delta"


def validate_sample(counts, total, seconds):
    fps = sum(counts.values()) / seconds
    mbps = total * 8 / seconds / 1_000_000
    print(f"1080p mixed motion: {fps:.1f} packets/s, {mbps:.2f} Mbps, {dict(counts)}")
    assert fps >= 45, "Capture did not sustain motion"
    assert (counts["idr"] + counts["recovery"]) / seconds < 5, "Repeated recovery flooded the stream"
    assert mbps < 5, "Mixed motion exceeded the 5 Mbps test link"


def check(capture_path):
    processes = []
    try:
        with tempfile.TemporaryDirectory() as work, tempfile.TemporaryFile() as number:
            source = Path(work) / "mixed-motion"
            subprocess.run(["cc", "-O2", "-Wall", "-Werror",
                            str(Path(__file__).with_suffix(".c")),
                            "-o", str(source), "-lX11"], check=True)
            xvfb = subprocess.Popen(
                ["Xvfb", "-displayfd", str(number.fileno()), "-screen", "0",
                 "1920x1080x24", "-nolisten", "tcp"],
                pass_fds=(number.fileno(),), stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            processes.append(xvfb)
            deadline = time.monotonic() + 5
            while os.fstat(number.fileno()).st_size == 0:
                assert time.monotonic() < deadline and xvfb.poll() is None, "Xvfb failed"
                time.sleep(0.02)
            number.seek(0)
            env = dict(os.environ, DISPLAY=":" + number.read().decode().strip(),
                       POOF_REGION_PATCHES="1")
            processes.append(subprocess.Popen([str(source)], env=env))
            capture = subprocess.Popen([str(capture_path)], env=env,
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            processes.append(capture)
            # Let the video rate controller settle before measuring.
            warmup = time.monotonic() + 1
            while time.monotonic() < warmup:
                packet(capture.stdout)
            counts = Counter()
            total = 0
            start = time.monotonic()
            while time.monotonic() - start < 4:
                flags, length = packet(capture.stdout)
                kind = packet_kind(flags)
                counts[kind] += 1
                total += length
            seconds = time.monotonic() - start
            validate_sample(counts, total, seconds)
    finally:
        for process in reversed(processes):
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            for pipe in (process.stdin, process.stdout, process.stderr):
                if pipe is not None:
                    pipe.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    check(parser.parse_args().capture.resolve())
