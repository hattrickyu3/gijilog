"""Haas-ja v1.5 のモデルを models/ へ取得し SHA-256 を検証するスクリプト。

使い方：
    python scripts/download_model.py            三値版（約168MB、既定）
    python scripts/download_model.py q4         4ビット版（約323MB）

取得元は third-party-notices/model.txt に書いた版（コミット）に固定する。
"""

from __future__ import annotations

import hashlib
import pathlib
import sys
import urllib.request

MODEL_REVISION = "fcf26b08e09086a101995644c6d29cfc28cf9563"
MODEL_BASE_URL = (
    "https://huggingface.co/StudioYebisu-ship-it/Haas-ja-v1.5-Ternary-4bit"
    f"/resolve/{MODEL_REVISION}/output/"
)
# 種類 → (ファイル名, SHA-256)
MODELS = {
    "ternary": (
        "haas-ja-ternary.safetensors",
        "7336e3c5430803d504587f0365b16488f444116f6c6b8f087c57ceb62f0ab1c7",
    ),
    "q4": (
        "haas-ja-q4.safetensors",
        "559901173f1b651fea2d6c776d3eef2b1b69a857b7a31cb7043a38c05c62443f",
    ),
}


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest().lower()


def main() -> int:
    variant = sys.argv[1] if len(sys.argv) > 1 else "ternary"
    if variant not in MODELS:
        print(f"モデルの種類は {' / '.join(MODELS)} から選んでください（受け取った値：{variant}）", file=sys.stderr)
        return 2
    filename, expected_sha256 = MODELS[variant]
    model_url = MODEL_BASE_URL + filename

    models_dir = pathlib.Path(__file__).resolve().parent.parent / "models"
    models_dir.mkdir(parents=True, exist_ok=True)
    dest = models_dir / filename

    if dest.exists():
        digest = sha256_file(dest)
        if digest == expected_sha256:
            print(f"Already downloaded and verified: {dest}")
            return 0
        print(f"Existing file checksum mismatch ({digest}); re-downloading...")

    print(f"Downloading {model_url} -> {dest}")
    urllib.request.urlretrieve(model_url, dest)
    digest = sha256_file(dest)
    if digest != expected_sha256:
        print(f"SHA-256 mismatch! expected={expected_sha256}, got={digest}", file=sys.stderr)
        return 1
    print(f"Verified OK: {dest} ({dest.stat().st_size} bytes, SHA-256={digest})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
