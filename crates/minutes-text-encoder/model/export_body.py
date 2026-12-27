"""NexteraBERT v2 の公式コードから、計算の手順だけの ONNX を書き出す。

    python export_body.py <公式の配布物を置いたフォルダ> <書き出すファイル>

配布物（版は README.md）を全部同じフォルダに置いておく。要るもの：torch, onnx, numpy, safetensors, transformers。
アプリの組み立てには要らない。手順を作り直す時だけ使う。
"""

import importlib
import json
import struct
import sys
import tempfile
from pathlib import Path

import numpy as np
import onnx
import torch
from onnx import TensorProto, numpy_helper

SLOTS, WIDTH = 128, 256
SMALLEST_OUTSIDE = 256  # これより小さい定数（バイト）は手順の中に残す


def rms_norm(x, shape, weight=None, eps=None):
    """torch.rms_norm と同じ計算を、ONNX に書き出せる基本の計算だけで書いたもの"""
    eps = torch.finfo(x.dtype).eps if eps is None else eps
    dims = tuple(range(-len(shape), 0))
    y = x * torch.rsqrt(x.pow(2).mean(dims, keepdim=True) + eps)
    return y if weight is None else y * weight


class GivenVectors(torch.nn.Module):
    """語の番号を引く代わりに、渡された列をそのまま返す。大きな語の列を手順に含めないため"""

    def __init__(self, weight):
        super().__init__()
        self.weight = weight

    def forward(self, _ids):
        return self.now


class Body(torch.nn.Module):
    """x：語ごとの列 (1, SLOTS, WIDTH)、mask：本物の語なら1 (1, SLOTS) → 語ごとの、文脈を見た列"""

    def __init__(self, encoder):
        super().__init__()
        self.encoder = encoder

    def forward(self, x, mask):
        self.encoder.embedding.now = x
        ids = torch.zeros(x.shape[:2], dtype=torch.long)
        return self.encoder(ids, attention_mask=mask)[0]


def export(folder: Path, dest: Path):
    sys.path.insert(0, str(folder.parent))
    loading = importlib.import_module(f"{folder.name}.loading")
    model, _, _ = loading.load_for_task(str(folder), "embedding")
    encoder = model.eval().encoder
    torch.nn.functional.rms_norm = rms_norm
    torch.rms_norm = rms_norm
    encoder.embedding = GivenVectors(encoder.embedding.weight)
    sample = (torch.randn(1, SLOTS, WIDTH), torch.ones(1, SLOTS))
    torch.onnx.export(
        Body(encoder).eval(), sample, str(dest), input_names=["x", "mask"], output_names=["h"],
        opset_version=17, dynamo=False, do_constant_folding=True,
    )


def official_weights(path: Path):
    """(中身, ファイルの中の位置, 向きを変えたか) を並べる"""
    raw = path.read_bytes()
    size = struct.unpack("<Q", raw[:8])[0]
    for name, info in json.loads(raw[8 : 8 + size]).items():
        if name == "__metadata__":
            continue
        start, end = (8 + size + at for at in info["data_offsets"])
        yield raw[start:end], start, False
        if len(info["shape"]) == 2:
            turned = np.frombuffer(raw[start:end], "<f4").reshape(info["shape"]).T
            yield turned.tobytes(), start, True


def point_at_weights(graph, weights: Path):
    """公式の重みと1ビットも違わない定数を、ファイルの中の場所を指す印に替える"""
    known = {}
    for content, start, turned in official_weights(weights):
        known.setdefault(content, (start, turned))
    kept = 0
    for constant in list(graph.initializer):
        content = numpy_helper.to_array(constant).tobytes()
        if len(content) < SMALLEST_OUTSIDE or content not in known:
            kept += len(content)
            continue
        start, turned = known[content]
        if turned:
            name = constant.name
            constant.name = f"{name}_t"
            constant.dims[:] = constant.dims[::-1]
            turn = onnx.helper.make_node("Transpose", [constant.name], [name], perm=[1, 0], name=f"{name}_turn")
            graph.node.insert(0, turn)
        constant.ClearField("raw_data")
        constant.ClearField("float_data")
        constant.data_location = TensorProto.EXTERNAL
        place = {"location": weights.name, "offset": str(start), "length": str(len(content))}
        for key, value in place.items():
            constant.external_data.add(key=key, value=value)
    return kept


def main():
    folder, dest = (Path(arg).resolve() for arg in sys.argv[1:3])
    with tempfile.TemporaryDirectory() as work:
        whole = Path(work) / "whole.onnx"
        export(folder, whole)
        model = onnx.load(str(whole))
    kept = point_at_weights(model.graph, folder / "model.safetensors")
    for node in model.graph.node:
        node.doc_string = ""
    del model.graph.value_info[:]
    model.producer_name, model.doc_string = "nexterabert-v2 body", ""
    onnx.save(model, str(dest))
    print(f"手順 {dest.stat().st_size:,} バイト、うち中に残した定数 {kept:,} バイト")


if __name__ == "__main__":
    main()
