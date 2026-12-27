#!/bin/sh
# 整形・静的検査・型・テストをまとめて確かめる。先に組み立て、独立したテストは同時に走らせる。
#   Git Bash で：sh scripts/check.sh
cd "$(dirname "$0")/.." || exit 1
log=$(mktemp -d)
cargo fmt -p minutes-contract -p minutes-core -p minutes-capture -p minutes-fetch -p minutes-speaker -p minutes-text-encoder -p minutes-link -p minutes-mcp --check || exit 1
(cd app/src-tauri && cargo fmt --check) || exit 1
cargo clippy -q -p minutes-contract -p minutes-core -p minutes-capture -p minutes-fetch -p minutes-speaker -p minutes-text-encoder -p minutes-link -p minutes-mcp --all-targets -- -D warnings || exit 1
cargo test -q --workspace --no-run 2>&1 || exit 1

(cd app && npm test) >"$log/web-test" 2>&1 & pids="$! web-test"
(cd app && npm run build) >"$log/web-build" 2>&1 & pids="$pids $! web-build"
# アプリの殻だけは MSVC で組み立てる（app/src-tauri/rust-toolchain.toml）
(cd app/src-tauri && cargo clippy -q --all-targets -- -D warnings) >"$log/app-shell" 2>&1 & pids="$pids $! app-shell"
cargo test --workspace --lib --bins >"$log/lib" 2>&1 & pids="$pids $! lib"
cargo test -p minutes-speaker --doc >"$log/speaker-doc" 2>&1 & pids="$pids $! speaker-doc"
# T-24 はモデル（約51MB、Git に入れていない）が要る。無ければ、モデルの要らない分だけ確かめる
with_model=""
if [ -f models/speaker.onnx ]; then with_model="--include-ignored"; else echo "models/speaker.onnx が無いので、T-24 の一部を飛ばします"; fi
cargo test --workspace --test t24_same_as_official -- $with_model >"$log/t24" 2>&1 & pids="$pids $! t24"
# T-47 も同じ。モデルは約126MBと約6MB
with_model=""
if [ -f models/nexterabert-v2-jaen-extratiny.safetensors ]; then with_model="--include-ignored"; else echo "models/nexterabert-v2-jaen-extratiny.safetensors が無いので、T-47 の一部を飛ばします"; fi
cargo test --workspace --test t47_same_as_official_text -- $with_model >"$log/t47" 2>&1 & pids="$pids $! t47"
# 配布物に付けるライセンス表記が、今の部品とそろっているか
(python -B scripts/test_make_notices.py && python -B scripts/make_notices.py --check) >"$log/notices" 2>&1 & pids="$pids $! notices"
for file in crates/minutes-core/tests/*.rs crates/minutes-link/tests/*.rs crates/minutes-mcp/tests/*.rs; do
    name=$(basename "$file" .rs)
    # 上の組み立てと同じ条件（--workspace）にして、作り直しを避ける
    cargo test --workspace --test "$name" >"$log/$name" 2>&1 & pids="$pids $! $name"
done

failed=0
set -- $pids
while [ $# -gt 0 ]; do
    if wait "$1"; then
        echo "合格 $2：$(grep -hE '^test result|Tests ' "$log/$2" | sed 's/; 0 measured.*//' | tr '\n' ' ')"
    else
        echo "不合格 $2"; cat "$log/$2"; failed=1
    fi
    shift 2
done
rm -r "$log"
exit $failed
