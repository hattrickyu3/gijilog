//! WAV を流す試験用の入口（段階M2）。画面もマイクも使わず、録音の代わりに WAV を読む。
//!
//! 使い方：
//!   wav_session run     --wav 入力.wav --out フォルダ --model モデル [--seconds 600] [--title 題名] [--realtime] [--words 語.json] [--speaker speaker.onnx] [--text-model model.safetensors --text-words tokenizer.json] [--ai-reader gijilog-mcp.exe]
//!   wav_session compare --session フォルダ --saved フォルダ --models A,B [--threads 8] [--every 1] --out 結果.json
//!   wav_session study   --wav 入力.wav --model モデル [--seconds 600] --out 結果.json
//!
//! `--words` は `[["表記", ["読み", …]], …]`。渡すと、その言葉を聞き取りの手がかりにも使う（語彙ブースト）。
//!
//! `--speaker` を渡すと、アプリと同じ話者係も動かし、行に番号を付ける（影響を測るため）。
//! `--text-model` と `--text-words` を渡すと、文を読む係も動かし、重要な発言を選ぶ。
//! `--ai-reader` に開発ビルドの中継ぎを渡すと、録音の間、つないだ AI が別の議事録を読み続ける（T-62）。
//!
//! 約束：
//!   - 入力の WAV は読むだけで、変えない
//!   - 結果の JSON と標準出力に、文字起こしの本文を出さない（件数・長さ・時間だけ）
//!   - 書き出し先がクラウド同期の中なら断る

mod compare;
mod readers;
mod run;
mod study;
mod support;
mod texts;
mod voices;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let result = support::Options::parse(args).and_then(|options| match command.as_str() {
        "run" => run::run(&options),
        "compare" => compare::run(&options),
        "study" => study::run(&options),
        _ => Err("最初の言葉は run / compare / study のどれかにしてください".into()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("失敗：{error}");
            ExitCode::FAILURE
        }
    }
}
