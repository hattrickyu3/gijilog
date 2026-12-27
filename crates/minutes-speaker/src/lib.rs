//! 声を聞き分ける部品（設計書 Phase 2 の 4.2節・5章）。
//!
//! 約束：
//!   - 音も声の特徴も、保存しない・通信しない。ファイルを読むのは、計算ファイル（speaker.onnx）を開く時だけ
//!   - 声の特徴（`VoiceFeature`）は、記録や画面に出せる形に変えられない（`Serialize` も `Debug` も無い）
//!   - 外へ返してよいのは、まとまりの番号だけ

mod feature;
mod group;
mod memory;
mod model;

pub use feature::{VoiceFeature, FEATURE_SIZE};
pub use group::{group_voices, CLOSE_VOICE, SAME_VOICE};
pub use memory::VoiceMemory;
pub use model::{SpeakerError, SpeakerModel, WINDOW_SAMPLES};
