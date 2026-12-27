//! 開発ビルドだけで使う動作確認用のコマンド。任意のパスを受け取るので、配布用には入れない（設計書 7.1）。

use std::sync::Mutex;

use haas_core::HaasModel;
use minutes_contract::{
    recommend_threads, EngineStatus, TranscriptionOutput, ValidatedModelPath, ValidatedThreads,
    ValidatedWavPath,
};
use tauri::State;

/// 前に読んだモデル。続けて試す時に読み直さない
#[derive(Default)]
pub struct ModelCache {
    loaded_path: Option<String>,
    model: Option<HaasModel>,
}

/// 画面側から呼ばれる疎通確認コマンド。
///
/// 約束：
///   - 事前条件：model_path は .safetensors 拡張子を持つ非空文字列
///   - 事後条件：エンジン名・バージョン・モデル存在有無・推奨スレッド数を返す
///   - 外への影響：指定モデルパスの存在確認（読み取りのみ）
#[tauri::command]
pub fn get_engine_status(model_path: String) -> Result<EngineStatus, String> {
    let validated = ValidatedModelPath::new(&model_path)?;
    let exists = validated.as_path().is_file();
    let parallel = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    Ok(EngineStatus {
        engine_name: "haas-core (Haas-ja v1.5)".into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        model_path: validated.as_path().display().to_string(),
        model_exists: exists,
        recommended_threads: recommend_threads(parallel),
    })
}

/// 画面側から呼ばれる単発 WAV 文字起こしコマンド。
///
/// 約束：
///   - 事前条件：wav_path (.wav) と model_path (.safetensors) が実在し、threads が 1〜64 であること
///   - 事後条件：文字起こし本文・音声長・処理時間・RTFx を返す
///   - 外への影響：モデルと WAV ファイルを読み取り、キャッシュにモデルを保持して CPU 推論を行う
#[tauri::command(async)]
pub fn transcribe_wav_file(
    wav_path: String,
    model_path: String,
    threads: Option<usize>,
    cache: State<'_, Mutex<ModelCache>>,
) -> Result<TranscriptionOutput, String> {
    let wav = ValidatedWavPath::new(&wav_path)?;
    let model = ValidatedModelPath::new(&model_path)?;
    let thread_count = ValidatedThreads::new(threads.unwrap_or(8))?;

    if !model.as_path().is_file() {
        return Err(format!(
            "モデルファイルが見つかりません：{}",
            model.as_path().display()
        ));
    }
    if !wav.as_path().is_file() {
        return Err(format!(
            "音声ファイルが見つかりません：{}",
            wav.as_path().display()
        ));
    }

    let model_key = model.as_path().display().to_string();
    let mut guard = cache
        .lock()
        .map_err(|_| "モデルキャッシュのロック取得に失敗しました".to_string())?;

    if guard.loaded_path.as_deref() != Some(model_key.as_str()) {
        let loaded = HaasModel::load(model.as_path())
            .map_err(|e| format!("モデルの読み込みに失敗しました：{e}"))?;
        guard.loaded_path = Some(model_key.clone());
        guard.model = Some(loaded);
    }

    let loaded_model = guard
        .model
        .as_ref()
        .ok_or_else(|| "モデルが初期化されていません".to_string())?;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(thread_count.value())
        .build()
        .map_err(|e| format!("推論スレッドプールの生成に失敗しました：{e}"))?;

    let res = pool
        .install(|| loaded_model.transcribe_wav(wav.as_path()))
        .map_err(|e| format!("文字起こしに失敗しました：{e}"))?;

    Ok(TranscriptionOutput {
        text: res.text,
        audio_seconds: res.audio_seconds,
        elapsed_ms: res.elapsed_ms,
        rtf_x: res.rtf_x,
        model_path: model_key,
    })
}
