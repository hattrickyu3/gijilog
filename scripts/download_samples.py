"""Google FLEURS 日本語（test）から短い検証用音声（16kHz WAV）を3件取得するスクリプト。"""

from __future__ import annotations

import json
import pathlib
import sys
import urllib.error
import urllib.request

DATASETS_SERVER_URL = (
    "https://datasets-server.huggingface.co/rows"
    "?dataset=google%2Ffleurs&config=ja_jp&split=test&offset=0&length=5"
)
FLEURS_TEST_TSV_URL = (
    "https://huggingface.co/datasets/google/fleurs/resolve/main/data/ja_jp/test.tsv"
)
FLEURS_TEST_TAR_URL = (
    "https://huggingface.co/datasets/google/fleurs/resolve/main/data/ja_jp/audio/test.tar.gz"
)


def fetch_via_datasets_server(out_dir: pathlib.Path, limit: int = 3) -> bool:
    req = urllib.request.Request(
        DATASETS_SERVER_URL, headers={"User-Agent": "gijilog/0.9"}
    )
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except Exception as exc:
        print(f"datasets-server API failed: {exc}", file=sys.stderr)
        return False

    rows = data.get("rows", [])
    if not rows:
        print("datasets-server returned 0 rows", file=sys.stderr)
        return False

    refs = []
    for idx, item in enumerate(rows[:limit], start=1):
        row = item["row"]
        audio_info = row["audio"][0]
        audio_url = audio_info["src"]
        fname = f"fleurs_ja_test_{idx:02d}.wav"
        dest = out_dir / fname
        urllib.request.urlretrieve(audio_url, dest)
        refs.append(
            {
                "file": fname,
                "fleurs_id": row.get("id"),
                "num_samples": row.get("num_samples"),
                "raw_transcription": row.get("raw_transcription"),
                "transcription": row.get("transcription"),
            }
        )
        print(f"[API] saved {fname} ({dest.stat().st_size} bytes)")
        print(f"      ref: {row.get('raw_transcription')}")

    (out_dir / "fleurs_references.json").write_text(
        json.dumps(refs, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return True


def fetch_via_stream_tar(out_dir: pathlib.Path, limit: int = 3) -> bool:
    import tarfile

    print("Falling back to streaming first WAV entries from FLEURS test.tar.gz...")
    tsv_req = urllib.request.Request(
        FLEURS_TEST_TSV_URL, headers={"User-Agent": "gijilog/0.9"}
    )
    with urllib.request.urlopen(tsv_req, timeout=30) as resp:
        tsv_lines = resp.read().decode("utf-8").splitlines()

    tsv_map: dict[str, dict[str, str]] = {}
    for line in tsv_lines:
        parts = line.split("\t")
        if len(parts) >= 4:
            tsv_map[parts[1]] = {
                "fleurs_id": parts[0],
                "raw_transcription": parts[2],
                "transcription": parts[3],
                "num_samples": parts[5] if len(parts) > 5 else "",
            }

    tar_req = urllib.request.Request(
        FLEURS_TEST_TAR_URL, headers={"User-Agent": "gijilog/0.9"}
    )
    refs = []
    with urllib.request.urlopen(tar_req, timeout=60) as resp:
        with tarfile.open(fileobj=resp, mode="r|gz") as tf:
            for member in tf:
                if not member.isfile() or not member.name.endswith(".wav"):
                    continue
                base = pathlib.Path(member.name).name
                if base not in tsv_map:
                    continue
                idx = len(refs) + 1
                fname = f"fleurs_ja_test_{idx:02d}.wav"
                dest = out_dir / fname
                extracted = tf.extractfile(member)
                if extracted is None:
                    continue
                dest.write_bytes(extracted.read())
                meta = tsv_map[base]
                refs.append(
                    {
                        "file": fname,
                        "source_name": base,
                        "fleurs_id": meta["fleurs_id"],
                        "num_samples": int(meta["num_samples"])
                        if meta["num_samples"].isdigit()
                        else None,
                        "raw_transcription": meta["raw_transcription"],
                        "transcription": meta["transcription"],
                    }
                )
                print(f"[TAR] saved {fname} ({dest.stat().st_size} bytes)")
                print(f"      ref: {meta['raw_transcription']}")
                if len(refs) >= limit:
                    break

    if not refs:
        return False

    (out_dir / "fleurs_references.json").write_text(
        json.dumps(refs, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return True


def main() -> int:
    out_dir = pathlib.Path(__file__).resolve().parent.parent / "samples"
    out_dir.mkdir(parents=True, exist_ok=True)
    if fetch_via_datasets_server(out_dir, limit=3):
        return 0
    if fetch_via_stream_tar(out_dir, limit=3):
        return 0
    print("Failed to fetch FLEURS samples.", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
