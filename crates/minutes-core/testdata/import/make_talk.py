"""取り込みの試験（T-72）で使う、作り物の音声を作る。人の声も、録音も入っていない。

使い方：python make_talk.py ffmpegの場所

中身はどれも同じ：440Hz の音3秒と無音2秒を、音の大きさを 4000・8000・12000 と変えて3回。
"""

import math
import pathlib
import struct
import subprocess
import sys
import wave

RATE = 16_000
here = pathlib.Path(__file__).parent
source = here / "talk.wav"
samples = []
for loudness in (4_000, 8_000, 12_000):
    samples += [round(loudness * math.sin(i * 440 * math.tau / RATE)) for i in range(3 * RATE)]
    samples += [0] * (2 * RATE)
with wave.open(str(source), "wb") as out:
    out.setnchannels(1)
    out.setsampwidth(2)
    out.setframerate(RATE)
    out.writeframes(struct.pack(f"<{len(samples)}h", *samples))
for name, options in {
    "talk.mp3": ["-af", "pan=stereo|c0=c0|c1=c0", "-ar", "44100", "-b:a", "64k"],
    "talk.m4a": ["-ar", "48000", "-c:a", "aac", "-b:a", "48k"],
    "talk-lossless.m4a": ["-c:a", "alac"],
}.items():
    subprocess.run(
        [sys.argv[1], "-v", "error", "-y", "-i", str(source), "-map_metadata", "-1", "-fflags", "+bitexact",
         "-flags:a", "+bitexact", *options, str(here / name)],
        check=True,
    )
source.unlink()
