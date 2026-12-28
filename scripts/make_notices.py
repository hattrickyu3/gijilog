"""配布用の exe と APK に入る外の部品の、ライセンス表記の一覧を作る。

使い方：
    python scripts/make_notices.py            一覧を作り直す
    python scripts/make_notices.py --check    今の一覧が最新かを見るだけ（古ければ終了コード 1）

作るもの：third-party-notices/app-rust.txt（Rust の部品）・app-web.txt（画面の部品）・
app-android.txt（Android 版にだけ入る、Rust と Java・Kotlin の部品）。
部品を足した時・版を上げた時に作り直す。

約束：
  - 部品の名前と版は、固定した版の表（Cargo.lock・package-lock.json・gradle.lockfile）からだけ決める
  - ライセンスの全文が見つからない部品があれば、一覧を作らずに止まる
  - 書き込むのは上の3つのファイルだけ。通信はしない
"""

from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
from collections.abc import Iterable
from dataclasses import dataclass

ROOT = pathlib.Path(__file__).resolve().parent.parent
SHELL = ROOT / "app" / "src-tauri"
WEB = ROOT / "app"
NOTICES = ROOT / "third-party-notices"
TARGET = "x86_64-pc-windows-msvc"
PHONE_TARGET = "aarch64-linux-android"
PHONE_LOCK = SHELL / "gen" / "android" / "app" / "gradle.lockfile"
PHONE_CLASSPATH = "universalReleaseRuntimeClasspath"

LICENSE_NAME = re.compile(r"(licen[cs]e|copying|notice|copyright|unlicense)", re.IGNORECASE)
# これより短い文は「別のファイルを見よ」という案内とみなし、全文とは数えない
FULL_TEXT_CHARS = 300
NOT_A_TEXT = {".rs", ".js", ".ts", ".map", ".html", ".spdx", ".json", ".toml"}

# 配布元の crate に文が入っていない部品。同じ版の公式の置き場から写した文（upstream/）で補う
UPSTREAM = {
    "alloc-stdlib": ["alloc-stdlib.txt"],
    "dasp_sample": ["dasp_sample.txt"],
    "earshot": ["earshot.txt"],
    "jni": ["jni.txt"],
    "jni-macros": ["jni.txt"],
    "jni-sys-macros": ["jni-sys.txt"],
    "ndk": ["ndk.txt"],
    "ndk-context": ["ndk.txt"],
    "ndk-sys": ["ndk.txt"],
    "nom-language": ["nom-language.txt"],
    "selectors": ["mpl-2.0.txt"],
    "tauri-plugin": ["tauri-plugin.txt"],
    "tract-extra": ["tract.txt"],
    "tract-transformers": ["tract.txt"],
    "webview2-com": ["webview2-com.txt"],
    "webview2-com-macros": ["webview2-com.txt"],
    # 中に、Microsoft の WebView2Loader（BSD）が入っている
    "webview2-com-sys": ["webview2-com.txt", "webview2-loader.txt"],
}

RUST_TITLE = """ぎじログが使う Rust の部品

配布用の exe（Windows 64ビット）と、その中にある AI との中継ぎを組み立てる時に使う、外の部品の全部です。
組み立ての時にだけ動き、exe には入らない部品も含みます。
Rust の標準ライブラリの表記は rust.txt（アプリの中では「聞き取りエンジンの元の版に
付いていた、部品の表記」）の 1章と5章にあります。
MPL-2.0 の部品は変更していません。元のコードは、それぞれの「入手元」から取得できます。"""

WEB_TITLE = """ぎじログが使う画面の部品

配布用の exe の画面に入る、外の部品の全部です。"""


PHONE_TITLE = """ぎじログの Android 版にだけ入る部品

配布用の APK（arm64）を組み立てる時に使う外の部品のうち、Windows 版には入らない物です。
両方に入る物は、「Rust の部品」（app-rust.txt）と「画面の部品」（app-web.txt）にあります。
Java・Kotlin の部品は、どれも変更していません。"""

# Java・Kotlin の部品の、名前の始まりと配布元。どれも、配布元の案内（POM）で Apache-2.0 と確かめた
APACHE_GROUPS = {
    "androidx.": "https://maven.google.com/web/index.html#",
    "com.google.android.material": "https://maven.google.com/web/index.html#",
    "com.fasterxml.jackson": "https://central.sonatype.com/artifact/",
    "com.google.errorprone": "https://central.sonatype.com/artifact/",
    "com.google.guava": "https://central.sonatype.com/artifact/",
    "org.jetbrains": "https://central.sonatype.com/artifact/",
    "org.jspecify": "https://central.sonatype.com/artifact/",
}


class MissingLicense(ValueError):
    """ライセンスの全文が見つからない部品がある"""


@dataclass(frozen=True)
class Component:
    """外の部品1つ。いつでも：案内だけでない、ライセンスの全文を1つ以上持つ"""

    name: str
    version: str
    license: str
    source: str
    texts: tuple[str, ...]

    def __post_init__(self) -> None:
        if not any(len(text.strip()) >= FULL_TEXT_CHARS for text in self.texts):
            raise MissingLicense(
                f"{self.name} {self.version} のライセンスの全文がありません。"
                "公式の置き場から third-party-notices/upstream/ へ写し、UPSTREAM に足してください"
            )


def render(title: str, components: Iterable[Component]) -> str:
    """一覧の文を作る。同じ文は1回だけ書き、番号で指す。渡す順番で結果は変わらない"""
    ordered = sorted(components, key=lambda c: (c.name, c.version))
    if not ordered:
        raise ValueError("部品が1つもありません")
    numbers: dict[str, int] = {}
    bodies: list[str] = []
    entries: list[str] = []
    for component in ordered:
        used: list[int] = []
        for text in component.texts:
            key = " ".join(text.split())
            if key not in numbers:
                numbers[key] = len(numbers) + 1
                bodies.append(text.strip("\r\n"))
            if numbers[key] not in used:
                used.append(numbers[key])
        entries.append(
            f"{component.name} {component.version}\n"
            f"    ライセンス：{component.license}\n"
            f"    入手元：{component.source}\n"
            f"    全文 {' '.join(f'[{n}]' for n in used)}"
        )
    line = "-" * 68
    full = [f"{line}\n[{n}]\n{line}\n{body}" for n, body in enumerate(bodies, 1)]
    return "\n\n".join(
        [title, f"部品（{len(entries)}個）", *entries, f"ライセンスの全文（{len(full)}件）", *full]
    ) + "\n"


def read_texts(folder: pathlib.Path) -> list[str]:
    """部品のフォルダから、ライセンスの文を読む"""
    files = sorted(
        path
        for path in folder.rglob("*")
        if path.is_file()
        and LICENSE_NAME.match(path.name)
        and path.suffix.lower() not in NOT_A_TEXT
        and "node_modules" not in path.relative_to(folder).parts
    )
    texts = [path.read_text(encoding="utf-8", errors="replace") for path in files]
    return [text for text in texts if text.strip()]


def cargo(folder: pathlib.Path, *args: str) -> str:
    return subprocess.run(
        ["cargo", *args, "--locked", "--offline"],
        cwd=folder, check=True, stdout=subprocess.PIPE, encoding="utf-8",
    ).stdout


def rust_components() -> list[Component]:
    """アプリの exe と、その中に埋め込む中継ぎの exe の部品。同じ部品の同じ版は1つにまとめる"""
    parts = crate_components(SHELL) + crate_components(ROOT, "--package", "minutes-mcp")
    return list({(part.name, part.version): part for part in parts}.values())


def phone_components(in_windows: list[Component]) -> list[Component]:
    """Android 版の部品から、Windows 版の一覧にある物を除いた残り"""
    listed = {(part.name, part.version) for part in in_windows}
    crates = [part for part in crate_components(SHELL, target=PHONE_TARGET) if (part.name, part.version) not in listed]
    return crates + java_components(PHONE_LOCK.read_text(encoding="utf-8"))


def java_components(lockfile: str) -> list[Component]:
    """固定した版の表から、配る APK に入る Java・Kotlin の部品を読む。知らない配布元があれば止まる"""
    apache = (NOTICES / "Apache-2.0.txt").read_text(encoding="utf-8")
    found = []
    for line in lockfile.splitlines():
        place, _, used_in = line.partition("=")
        if line.startswith("#") or PHONE_CLASSPATH not in used_in.split(",") or place == "empty":
            continue
        group, name, version = place.split(":")
        store = next((store for start, store in APACHE_GROUPS.items() if group.startswith(start)), None)
        if store is None:
            raise MissingLicense(f"{place} の配布元を知りません。ライセンスを確かめて APACHE_GROUPS に足してください")
        texts, license_name = [apache], "Apache-2.0"
        if group.startswith("com.fasterxml.jackson"):
            # 中に、数字を読む部品（MIT・BSD-2-Clause）が入っている
            texts.append((NOTICES / "upstream" / "jackson.txt").read_text(encoding="utf-8"))
            license_name = "Apache-2.0 AND MIT AND BSD-2-Clause"
        page = f"{group}:{name}:{version}" if "google.com" in store else f"{group}/{name}/{version}"
        found.append(Component(f"{group}:{name}", version, license_name, store + page, tuple(texts)))
    return found


def crate_components(folder: pathlib.Path, *package: str, target: str = TARGET) -> list[Component]:
    tree = cargo(folder, "tree", *package, "--target", target, "-e", "normal,build", "--prefix", "none", "-f", "{p}")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    metadata = cargo(folder, "metadata", "--format-version", "1", "--filter-platform", target)
    packages = json.loads(metadata)["packages"]
    found = []
    for package in packages:
        name, version = package["name"], package["version"]
        # source の無い物は、このリポジトリの中の部品
        if (name, f"v{version}") not in used or not package["source"]:
            continue
        texts = read_texts(pathlib.Path(package["manifest_path"]).parent)
        texts += [(NOTICES / "upstream" / f).read_text(encoding="utf-8") for f in UPSTREAM.get(name, [])]
        found.append(
            Component(
                name, version, package["license"] or "全文を参照",
                f"https://crates.io/crates/{name}/{version}", tuple(texts),
            )
        )
    return found


def web_components() -> list[Component]:
    packages = json.loads((WEB / "package-lock.json").read_text(encoding="utf-8"))["packages"]
    found = []
    for place, package in packages.items():
        if not place or package.get("dev") or package.get("optional"):
            continue
        name = place.rpartition("node_modules/")[2]
        installed = json.loads((WEB / place / "package.json").read_text(encoding="utf-8"))
        if installed["version"] != package["version"]:
            raise ValueError(f"{name} の版が package-lock.json と違います。app フォルダで npm ci をしてください")
        found.append(
            Component(
                name, package["version"], package.get("license") or "全文を参照",
                f"https://www.npmjs.com/package/{name}/v/{package['version']}",
                tuple(read_texts(WEB / place)),
            )
        )
    return found


def main() -> int:
    only_check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] and not only_check:
        print(__doc__, file=sys.stderr)
        return 2
    rust = rust_components()
    lists = {
        "app-rust.txt": render(RUST_TITLE, rust),
        "app-web.txt": render(WEB_TITLE, web_components()),
        "app-android.txt": render(PHONE_TITLE, phone_components(rust)),
    }
    old = []
    for name, text in lists.items():
        path = NOTICES / name
        if only_check:
            # 書き出した物と同じ読み方にそろえて比べる（改行の違いは見ない）
            now = path.read_text(encoding="utf-8") if path.exists() else ""
            if now.splitlines() != text.splitlines():
                old.append(name)
        else:
            path.write_text(text, encoding="utf-8", newline="\n")
            print(f"{path}：{len(text):,}字")
    if old:
        print(f"{'・'.join(old)} が古くなっています。python scripts/make_notices.py で作り直してください", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
