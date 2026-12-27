# nexterabert-v2-body.onnx

NexteraBERT v2 の日英版（`RikkaBotan/NexteraBERTv2-JaEn-extratiny`、版 `ba38c2b00938c19e3ea84729ac0b1a262bc06a47`、MIT）の、**計算の手順だけ**を ONNX の形にしたもの。

- 公式の ONNX は配布されていないので、公式のコードから `export_body.py` で書き出した。
- 重みは入っていない（中に残っているのは約4KBの小さな定数だけ）。重みは、利用者の PC が公式の配布元から取得した `model.safetensors` の中の場所で指す。だから、版の違う重みとは組み合わせられない。
- 1回に入る語は128（始まりと終わりの印を含む）。入口は、語の番号ではなく語ごとの列（256個の数）。
- 公式のコードと同じ値になることは、T-47（`tests/t47_same_as_official_text.rs`）で確かめている。
- `testdata/` の手本は、自作した文と、語の表からでたらめに作った文を、公式の部品（`tokenizers` と PyTorch 版の計算コード）に通して作った。

作り直す時：

```
python export_body.py <公式の配布物を置いたフォルダ> nexterabert-v2-body.onnx
```
