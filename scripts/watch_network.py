"""T-04：動いているアプリの通信を見張り、本体と画面係（WebView2）に分けて記録する。

使い方（PowerShell）：
    python scripts\\watch_network.py 結果.json
アプリを起動してから実行し、録音・編集・書き出しをしてアプリを閉じると、結果が出る。

約束：
  - 見るのは Windows が持つ接続の一覧（TCP・UDP）だけ。通信の中身は見ない。管理者の許可は要らない
  - 約20ミリ秒ごとに見る。それより短い接続は見落とし得る
  - 127.0.0.1 など、このPCの中だけの接続は「外」に数えない
"""

import ctypes
import ipaddress
import json
import struct
import sys
import time
from ctypes import wintypes

APP = "gijilog.exe"
WEBVIEW = "msedgewebview2.exe"
TCP_OWNER_PID_ALL, UDP_OWNER_PID = 5, 1
V4, V6 = 2, 23
LISTEN = 2

iphlpapi = ctypes.WinDLL("iphlpapi")
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)


class ProcessEntry(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD),
        ("usage", wintypes.DWORD),
        ("pid", wintypes.DWORD),
        ("heap", ctypes.c_size_t),
        ("module", wintypes.DWORD),
        ("threads", wintypes.DWORD),
        ("parent", wintypes.DWORD),
        ("priority", wintypes.LONG),
        ("flags", wintypes.DWORD),
        ("name", wintypes.WCHAR * 260),
    ]


kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
kernel32.Process32FirstW.argtypes = [wintypes.HANDLE, ctypes.POINTER(ProcessEntry)]
kernel32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(ProcessEntry)]
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]


def watched_processes() -> dict[int, str]:
    """アプリ本体と、その下で動く画面係の番号。値は「本体」か「画面」"""
    snapshot = kernel32.CreateToolhelp32Snapshot(2, 0)
    entry = ProcessEntry(size=ctypes.sizeof(ProcessEntry))
    found = []
    has_more = kernel32.Process32FirstW(snapshot, ctypes.byref(entry))
    while has_more:
        found.append((entry.pid, entry.parent, entry.name.lower()))
        has_more = kernel32.Process32NextW(snapshot, ctypes.byref(entry))
    kernel32.CloseHandle(snapshot)
    watched = {pid: "本体" for pid, _, name in found if name == APP}
    grew = True
    while grew:
        children = {
            pid: "画面"
            for pid, parent, name in found
            if parent in watched and pid not in watched and name == WEBVIEW
        }
        watched |= children
        grew = bool(children)
    return watched


def table(read, family: int, kind: int) -> bytes:
    size = wintypes.DWORD(0)
    read(None, ctypes.byref(size), False, family, kind, 0)
    while True:
        buffer = ctypes.create_string_buffer(size.value)
        status = read(buffer, ctypes.byref(size), False, family, kind, 0)
        if status == 0:
            return buffer.raw
        if status != 122:  # 122：読む間に一覧が伸びた
            raise ctypes.WinError(status)


def connections() -> list[tuple[int, str, str]]:
    """（プロセスの番号、種類、相手）。UDP は相手が分からないので、自分側の口を書く"""
    found = []
    tcp, udp = iphlpapi.GetExtendedTcpTable, iphlpapi.GetExtendedUdpTable
    raw = table(tcp, V4, TCP_OWNER_PID_ALL)
    for i in range(struct.unpack_from("<I", raw)[0]):
        state, _, _, remote, port, pid = struct.unpack_from("<6I", raw, 4 + 24 * i)
        if state != LISTEN:
            place = ipaddress.ip_address(struct.pack("<I", remote))
            found.append((pid, "TCP", place, port))
    raw = table(tcp, V6, TCP_OWNER_PID_ALL)
    for i in range(struct.unpack_from("<I", raw)[0]):
        at = 4 + 56 * i
        port, state, pid = struct.unpack_from("<3I", raw, at + 44)
        if state != LISTEN:
            found.append((pid, "TCP", ipaddress.ip_address(raw[at + 24 : at + 40]), port))
    raw = table(udp, V4, UDP_OWNER_PID)
    for i in range(struct.unpack_from("<I", raw)[0]):
        local, port, pid = struct.unpack_from("<3I", raw, 4 + 12 * i)
        found.append((pid, "UDP", ipaddress.ip_address(struct.pack("<I", local)), port))
    raw = table(udp, V6, UDP_OWNER_PID)
    for i in range(struct.unpack_from("<I", raw)[0]):
        at = 4 + 28 * i
        port, pid = struct.unpack_from("<2I", raw, at + 20)
        found.append((pid, "UDP", ipaddress.ip_address(raw[at : at + 16]), port))
    shown = []
    for pid, kind, place, port in found:
        if not place.is_loopback:
            port = struct.unpack(">H", struct.pack("<I", port)[:2])[0]
            shown.append((pid, kind, f"{place}:{port}" if kind == "TCP" else f"自分側 {place}:{port}"))
    return shown


def main() -> None:
    watched = watched_processes()
    if "本体" not in watched.values():
        sys.exit("アプリが動いていません。起動してから、もう一度実行してください")
    started = time.monotonic()
    looks = 0
    seen: dict[str, dict[str, list[float]]] = {"本体": {}, "画面": {}}
    next_scan = 0.0
    while True:
        now = time.monotonic() - started
        if now >= next_scan:
            watched = watched_processes()
            next_scan = now + 0.5
            if "本体" not in watched.values():
                break
        for pid, kind, place in connections():
            if pid in watched:
                span = seen[watched[pid]].setdefault(f"{kind} {place}", [round(now, 1), 0])
                span[1] = round(now, 1)
        looks += 1
        time.sleep(0.015)
    result = {
        "見張った秒数": round(now, 1),
        "見た回数": looks,
        "本体の外との通信": seen["本体"],
        "画面係の外との通信": seen["画面"],
    }
    text = json.dumps(result, ensure_ascii=False, indent=2)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="utf-8") as file:
            file.write(text)
    sys.stdout.reconfigure(encoding="utf-8")
    print(text)


if __name__ == "__main__":
    main()
