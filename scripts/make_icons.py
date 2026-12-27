"""アプリのアイコンを、文字なしの元画像1枚から全サイズ作る。

使い方（画像の部品 Pillow が要る）：
    python scripts/make_icons.py            作り直す
    python scripts/make_icons.py --check    今のアイコンが元画像どおりかを見るだけ（違えば終了コード 1）

元画像：app/src-tauri/icons/icon-1024.png（1024×1024）。替える時は、これを差し替えて作り直す。

約束：
  - どのサイズも、元画像を縮めただけの物。サイズごとに別の絵を使わない
  - 元画像が1024×1024でなければ、何も書かずに止まる
  - 書き込むのは icons/icon-*.png（元画像を除く）・icons/icon.ico・画面左上の app-icon.png だけ
"""

from __future__ import annotations

import io
import pathlib
import struct
import sys

from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
ICONS = ROOT / "app" / "src-tauri" / "icons"
SOURCE = ICONS / "icon-1024.png"
TITLE_BAR = ROOT / "app" / "src" / "assets" / "app-icon.png"
SOURCE_SIZE = 1024
PNG_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
ICO_SIZES = (16, 24, 32, 48, 64, 128, 256)
TITLE_BAR_SIZE = 64


def shrink(source: Image.Image, size: int) -> bytes:
    """元画像を size×size に縮めた PNG。"""
    out = io.BytesIO()
    source.resize((size, size), Image.Resampling.LANCZOS).save(out, "PNG", optimize=True)
    return out.getvalue()


def pack_ico(pngs: dict[int, bytes]) -> bytes:
    """PNG を、そのまま .ico に束ねる（256 は決まりで 0 と書く）。"""
    offset = 6 + 16 * len(pngs)
    entries = b""
    for size, png in pngs.items():
        entries += struct.pack("<4B2H2I", size % 256, size % 256, 0, 0, 1, 32, len(png), offset)
        offset += len(png)
    return struct.pack("<3H", 0, 1, len(pngs)) + entries + b"".join(pngs.values())


def render_all() -> dict[pathlib.Path, bytes]:
    """作るファイルと中身。まだ書かない。"""
    with Image.open(SOURCE) as image:
        if image.size != (SOURCE_SIZE, SOURCE_SIZE):
            raise SystemExit(f"元画像は{SOURCE_SIZE}×{SOURCE_SIZE}にしてください（今は {image.size}）：{SOURCE}")
        source = image.convert("RGBA")
    pngs = {size: shrink(source, size) for size in PNG_SIZES}
    files = {ICONS / f"icon-{size}.png": png for size, png in pngs.items()}
    files[ICONS / "icon.ico"] = pack_ico({size: pngs[size] for size in ICO_SIZES})
    files[TITLE_BAR] = pngs[TITLE_BAR_SIZE]
    return files


def main() -> int:
    files = render_all()
    if "--check" in sys.argv[1:]:
        stale = [path for path, data in files.items() if not path.exists() or path.read_bytes() != data]
        for path in stale:
            print(f"元画像と違います：{path.relative_to(ROOT)}")
        return 1 if stale else 0
    for path, data in files.items():
        path.write_bytes(data)
        print(f"{path.relative_to(ROOT)} {len(data):,} バイト")
    return 0


if __name__ == "__main__":
    sys.exit(main())
