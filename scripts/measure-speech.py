#!/usr/bin/env python3
"""Transcribe recordings with a speech model the way dictation does, and report what it took.

    scripts/measure-speech.py <zuse program> <model.gguf> <16 kHz mono PCM16 wav>...

Runs the program's own recognizer process (crates/speech/src/host.rs).
"""
import json
import os
import pathlib
import subprocess
import sys
import time
import wave


def peak_megabytes(pid: int) -> int | None:
    status = pathlib.Path(f"/proc/{pid}/status")
    if not status.exists():
        return None
    line = next(line for line in status.read_text().splitlines() if line.startswith("VmHWM"))
    return int(line.split()[1]) // 1024


def main() -> None:
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    program, model, *recordings = sys.argv[1:]
    threads = min(8, max(1, (os.cpu_count() or 4) // 2))
    began = time.monotonic()
    with subprocess.Popen([program, "--zuse-speech-host"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as host:
        def ask(request: dict, audio: bytes = b"") -> object:
            host.stdin.write(json.dumps(request).encode() + b"\n" + audio)
            host.stdin.flush()
            return json.loads(host.stdout.readline())

        ready = ask({"model": {"file": str(pathlib.Path(model).resolve()), "threads": threads, "words": []}})
        if ready != "ready":
            sys.exit(f"The model didn't load: {ready}")
        print(f"{pathlib.Path(model).name}: loaded in {time.monotonic() - began:.2f} s, {threads} threads")
        for path in recordings:
            with wave.open(path) as recording:
                if (recording.getframerate(), recording.getnchannels(), recording.getsampwidth()) != (16_000, 1, 2):
                    sys.exit(f"{path} is not 16 kHz mono PCM16")
                audio = recording.readframes(recording.getnframes())
            began = time.monotonic()
            answer = ask({"bytes": len(audio)}, audio)
            took = time.monotonic() - began
            peak = peak_megabytes(host.pid)
            print(f"{pathlib.Path(path).name}: {len(audio) / 32_000:.1f} s of speech in {took:.2f} s, "
                  f"{f'{peak} MB at most' if peak else 'memory not measured'}\n    {answer.get('text', answer)}")
        host.stdin.close()


if __name__ == "__main__":
    main()
