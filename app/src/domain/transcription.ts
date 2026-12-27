/**
 * 文字起こし入力と計測結果の約束（ドメインルール）。
 * すべて純粋な値と計算だけを扱い、通信やファイル操作は行わない。
 */

export const MIN_THREADS = 1;
export const MAX_THREADS = 64;
export const DEFAULT_THREADS = 8;
export const DEFAULT_MODEL_PATH = "../../models/haas-ja-ternary.safetensors";
export const DEFAULT_WAV_PATH = "../../samples/fleurs_ja_test_01.wav";

/**
 * 推論に使うスレッド数。
 *
 * 約束：
 *   - 事前条件：1以上64以下の整数であること
 *   - いつでも：value は 1〜64 の整数で不変
 */
export class ThreadCount {
  readonly value: number;

  constructor(value: number) {
    if (!Number.isInteger(value) || value < MIN_THREADS || value > MAX_THREADS) {
      throw new Error(
        `スレッド数は ${MIN_THREADS}〜${MAX_THREADS} の整数にしてください（受け取った値：${value}）`
      );
    }
    this.value = value;
  }
}

/**
 * 文字起こし対象の WAV 音声ファイルパス。
 *
 * 約束：
 *   - 事前条件：前後の空白を除いて空でなく、ファイル名本体があり、拡張子が .wav であること
 *   - いつでも：トリム済みの .wav パス文字列で不変
 */
export class AudioFilePath {
  readonly value: string;

  constructor(rawPath: string) {
    const trimmed = rawPath.trim();
    if (!trimmed) {
      throw new Error("音声ファイルのパスを入力してください");
    }
    const lower = trimmed.toLowerCase();
    if (!lower.endsWith(".wav")) {
      throw new Error("音声ファイルは .wav 形式を指定してください");
    }
    const baseName = trimmed.split(/[\\/]/).pop() ?? "";
    if (baseName.length <= ".wav".length) {
      throw new Error("音声ファイルのファイル名が空です");
    }
    this.value = trimmed;
  }
}

/**
 * 認識モデルの safetensors ファイルパス。
 *
 * 約束：
 *   - 事前条件：前後の空白を除いて空でなく、拡張子が .safetensors であること
 *   - いつでも：トリム済みの .safetensors パス文字列で不変
 */
export class ModelFilePath {
  readonly value: string;

  constructor(rawPath: string) {
    const trimmed = rawPath.trim();
    if (!trimmed) {
      throw new Error("モデルファイルのパスを入力してください");
    }
    if (!trimmed.toLowerCase().endsWith(".safetensors")) {
      throw new Error("モデルファイルは .safetensors 形式を指定してください");
    }
    this.value = trimmed;
  }
}

/**
 * 音声長（秒）と処理時間（ミリ秒）から実時間倍率（RTFx）を返す。
 *
 * 約束：
 *   - 事前条件：audioSeconds は 0 以上の有限数、elapsedMs は 0 より大きい有限数
 *   - 事後条件：audioSeconds / (elapsedMs / 1000) を返す（外への影響なし）
 */
export function calculateRtfx(audioSeconds: number, elapsedMs: number): number {
  if (!Number.isFinite(audioSeconds) || audioSeconds < 0) {
    throw new Error("音声の長さは 0以上の数値にしてください");
  }
  if (!Number.isFinite(elapsedMs) || elapsedMs <= 0) {
    throw new Error("処理時間は 0より大きい数値にしてください");
  }
  return audioSeconds / (elapsedMs / 1000);
}

/**
 * 実時間倍率（RTFx）を小数第1位の表示文字列へ整形する。
 *
 * 約束：
 *   - 事前条件：calculateRtfx と同じ
 *   - 事後条件："9.8x" 形式の文字列を返す（外への影響なし）
 */
export function formatRtfx(audioSeconds: number, elapsedMs: number): string {
  return `${calculateRtfx(audioSeconds, elapsedMs).toFixed(1)}x`;
}

export interface EngineStatus {
  engineName: string;
  appVersion: string;
  modelPath: string;
  modelExists: boolean;
  recommendedThreads: number;
}

export interface TranscriptionRecord {
  id: string;
  wavPath: string;
  text: string;
  audioSeconds: number;
  elapsedMs: number;
  rtfX: number;
  createdAt: string;
}
