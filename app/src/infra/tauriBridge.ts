/**
 * Rust（Tauri v2）側コマンドとの通信を担当する隔離層。
 * Tauri 呼び出し（副作用）はすべてこのファイルに集約する。
 */

import { getVersion } from "@tauri-apps/api/app";
import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { SegmentUpserted, SessionUpdated } from "../domain/liveSession";
import { toAppError, type Alert } from "../domain/minutesDisplay";
import {
  AudioFilePath,
  EngineStatus,
  ModelFilePath,
  ThreadCount,
} from "../domain/transcription";
import type { AiLinkView } from "../generated/AiLinkView";
import type { AiPeerKind } from "../generated/AiPeerKind";
import type { AiReadView } from "../generated/AiReadView";
import type { Bootstrap } from "../generated/Bootstrap";
import type { CoreEvent } from "../generated/CoreEvent";
import type { CorrectionPreview } from "../generated/CorrectionPreview";
import type { CorrectionReply } from "../generated/CorrectionReply";
import type { CorrectionSuggestion } from "../generated/CorrectionSuggestion";
import type { DictionaryCandidate } from "../generated/DictionaryCandidate";
import type { DictionaryEntryInput } from "../generated/DictionaryEntryInput";
import type { DictionaryEntryView } from "../generated/DictionaryEntryView";
import type { DownloadProgress } from "../generated/DownloadProgress";
import type { ExportStatus } from "../generated/ExportStatus";
import type { MemoReply } from "../generated/MemoReply";
import type { LineSpan } from "../generated/LineSpan";
import type { MicInfo } from "../generated/MicInfo";
import type { ModelStatus } from "../generated/ModelStatus";
import type { ModelVariant } from "../generated/ModelVariant";
import type { OnConflict } from "../generated/OnConflict";
import type { ReapplyReply } from "../generated/ReapplyReply";
import type { RelistenReply } from "../generated/RelistenReply";
import type { RecordingRequest } from "../generated/RecordingRequest";
import type { SaveRootCheck } from "../generated/SaveRootCheck";
import type { SectionReply } from "../generated/SectionReply";
import type { SegmentReply } from "../generated/SegmentReply";
import type { SessionSummary } from "../generated/SessionSummary";
import type { SessionView } from "../generated/SessionView";
import type { Settings } from "../generated/Settings";
import type { SettingsPatch } from "../generated/SettingsPatch";
import type { SpeakerModelStatus } from "../generated/SpeakerModelStatus";
import type { SummaryScope } from "../generated/SummaryScope";
import type { TextModelStatus } from "../generated/TextModelStatus";

export interface RawTranscribeResponse {
  text: string;
  audioSeconds: number;
  elapsedMs: number;
  rtfX: number;
  modelPath: string;
}

/**
 * Tauri デスクトップ実行環境（window.__TAURI_INTERNALS__）上で動いているか判定する。
 */
export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in window &&
    Boolean((window as Record<string, unknown>).__TAURI_INTERNALS__)
  );
}

/**
 * Rust 側の状態（エンジン名・モデル有無・推奨スレッド数）を取得する。
 *
 * 約束：
 *   - 事前条件：modelPath は有効な ModelFilePath
 *   - 事後条件：Rust コマンド get_engine_status の結果を返す
 *   - 外への影響：Tauri IPC 経由で Rust 側ファイル存在確認を呼ぶ
 */
export async function fetchEngineStatus(
  modelPath: ModelFilePath
): Promise<EngineStatus> {
  if (!isTauriRuntime()) {
    throw new Error(
      "現在はブラウザ単体で表示中です。Rust エンジンを呼ぶには Tauri アプリとして起動してください。"
    );
  }
  return invoke<EngineStatus>("get_engine_status", {
    modelPath: modelPath.value,
  });
}

/**
 * Rust 側の haas-core で指定 WAV ファイルを文字起こしする。
 *
 * 約束：
 *   - 事前条件：wavPath / modelPath / threads がそれぞれ検証済みの値オブジェクト
 *   - 事後条件：文字起こし結果と計測値（音声長・処理時間・RTFx）を返す
 *   - 外への影響：Tauri IPC 経由で Rust 側がモデルと WAV ファイルを読み込んで推論する
 */
export async function invokeTranscribeWav(
  wavPath: AudioFilePath,
  modelPath: ModelFilePath,
  threads: ThreadCount
): Promise<RawTranscribeResponse> {
  if (!isTauriRuntime()) {
    throw new Error(
      "ブラウザ単体モードでは Rust 推論を呼べません。CLI（haas-cli）または Tauri ビルド環境から実行してください。"
    );
  }
  return invoke<RawTranscribeResponse>("transcribe_wav_file", {
    wavPath: wavPath.value,
    modelPath: modelPath.value,
    threads: threads.value,
  });
}

export type RecordingLevel = Extract<CoreEvent, { inSpeech: unknown }>;

/** 命令を呼ぶ。失敗は、いつも AppError の形で投げる */
async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (reason) {
    throw toAppError(reason);
  }
}

/** 画面から頼めること（設計書 7.3・7.4） */
export const minutes = {
  bootstrap: () => call<Bootstrap>("app_bootstrap"),
  /** 「AI とつなぐ」の様子：オンか、つないだ相手、最近読まれた記録 */
  aiLink: () => call<AiLinkView>("ai_link_get"),
  turnAiLink: (isOn: boolean) => call<null>("ai_link_turn", { isOn }),
  /** つなぐ部品を作る。返すのは、AI の側に貼る文字。ファイルを渡す相手なら null で、そのフォルダが開く */
  connectAi: (kind: AiPeerKind) => call<string | null>("ai_connect", { kind }),
  disconnectAi: (kind: AiPeerKind) => call<null>("ai_disconnect", { kind }),
  /** その議事録を AI が読んだ記録。新しい順 */
  aiReads: (sessionId: string) => call<AiReadView[]>("ai_reads", { sessionId }),
  updateSettings: (patch: SettingsPatch) => call<Settings>("settings_update", { patch }),
  /** フォルダを選ぶ窓が開く。取り消したら null */
  pickSaveRoot: () => call<SaveRootCheck | null>("save_root_pick"),
  useDefaultSaveRoot: () => call<SaveRootCheck>("save_root_use_default"),
  /** ファイルを選ぶ窓が開く。取り消したら null */
  importModel: (variant: ModelVariant) => call<ModelStatus | null>("model_import", { variant }),
  /** モデルを取得する。終わるまで返らない。取りやめたら、取得する前の様子が返る */
  downloadModel: (variant: ModelVariant, onProgress: (progress: DownloadProgress) => void) => {
    const channel = new Channel<DownloadProgress>();
    channel.onmessage = onProgress;
    return call<ModelStatus>("model_download", { variant, onProgress: channel });
  },
  cancelModelDownload: (variant: ModelVariant) => call<null>("model_download_cancel", { variant }),
  selectModel: (variant: ModelVariant) => call<ModelStatus[]>("model_select", { variant }),
  listMics: () => call<MicInfo[]>("mic_list"),
  startMicTest: (deviceId: string | null) => call<null>("mic_test_start", { deviceId }),
  stopMicTest: () => call<null>("mic_test_stop"),
  startRecording: (request: RecordingRequest) => call<SessionView>("recording_start", { request }),
  /**
   * 音声ファイルを選ぶ窓が開き、選んだ1つを議事録にする。取り消したか、取りやめたら null。
   * onProgress には、選んだ後で、進んだ割合（0〜100）が届く。文字は、返った後に1行ずつ届く
   */
  importAudio: (onProgress: (percent: number) => void) => {
    const channel = new Channel<number>();
    channel.onmessage = onProgress;
    return call<SessionView | null>("audio_import", { onProgress: channel });
  },
  cancelAudioImport: () => call<null>("audio_import_cancel"),
  pauseRecording: (sessionId: string) => call<SessionSummary>("recording_pause", { sessionId }),
  /** deviceId が null なら、それまでと同じマイク */
  resumeRecording: (sessionId: string, deviceId: string | null) =>
    call<SessionSummary>("recording_resume", { sessionId, deviceId }),
  stopRecording: (sessionId: string) => call<SessionSummary>("recording_stop", { sessionId }),
  /** 今の録音に使っているマイクの番号 */
  recordingMic: (sessionId: string) => call<string>("recording_mic", { sessionId }),
  /** 録音を続けたまま、別のマイクに替える。開けなければ、今のマイクのまま続く */
  switchMic: (sessionId: string, deviceId: string) =>
    call<SessionSummary>("recording_switch_mic", { sessionId, deviceId }),
  /** 録音が使っている量（バイト） */
  storageUsed: () => call<number>("storage_used"),
  /** 自分のメモを足す。atMs が null なら、録音の「今の位置」に入れる */
  addMemo: (sessionId: string, atMs: number | null, text: string) =>
    call<MemoReply>("memo_add", { sessionId, atMs, text }),
  removeMemo: (sessionId: string, memoId: string) =>
    call<number>("memo_remove", { sessionId, memoId }),
  listSessions: () => call<SessionSummary[]>("session_list"),
  listCourses: () => call<string[]>("course_list"),
  renameSession: (sessionId: string, title: string, courseName: string | null) =>
    call<SessionSummary>("session_rename", { sessionId, title, courseName }),
  /** アプリの中の記録だけを消す。保存先の2ファイルは残る */
  deleteSession: (sessionId: string) => call<null>("session_delete", { sessionId }),
  exportSession: (sessionId: string, onConflict: OnConflict) =>
    call<ExportStatus>("session_export", { sessionId, onConflict }),
  openFolder: (sessionId: string) => call<null>("session_open_folder", { sessionId }),
  /** Android だけ：書き出した2ファイルを、ほかのアプリへ渡す。相手は、利用者が Android の画面で選ぶ */
  share: (sessionId: string) => call<null>("session_share", { sessionId }),
  /** Android だけ：2ファイルの写しを、利用者が選んだフォルダに置く。取り消したら false */
  saveCopy: (sessionId: string) => call<boolean>("session_save_copy", { sessionId }),
  /** 再生できる音声の場所（URL）。無ければ null */
  audioUrl: async (sessionId: string) => {
    const path = await call<string | null>("session_audio_path", { sessionId });
    return path === null ? null : convertFileSrc(path);
  },
  session: (sessionId: string) => call<SessionView>("session_get", { sessionId }),
  editSegment: (sessionId: string, segmentId: string, text: string) =>
    call<SegmentReply>("segment_edit", { sessionId, segmentId, text }),
  /** 認識結果に戻す */
  revertSegment: (sessionId: string, segmentId: string) =>
    call<SegmentReply>("segment_revert", { sessionId, segmentId }),
  /** name が空なら話者なし */
  setSpeaker: (sessionId: string, segmentId: string, name: string) =>
    call<SegmentReply>("segment_set_speaker", { sessionId, segmentId, name }),
  /** その行と同じ番号の行ぜんぶに名前を付ける。空なら番号に戻す */
  nameSpeaker: (sessionId: string, segmentId: string, name: string) =>
    call<number>("speaker_name", { sessionId, segmentId, name }),
  /** 録り終えた議事録の話者を、音声から分け始める。番号は、この後の知らせで届く */
  separateSpeakers: (sessionId: string) => call<number>("speaker_separate", { sessionId }),
  /** 声を聞き分けるモデルを取得する。約束は downloadModel と同じ */
  downloadSpeakerModel: (onProgress: (progress: DownloadProgress) => void) => {
    const channel = new Channel<DownloadProgress>();
    channel.onmessage = onProgress;
    return call<SpeakerModelStatus>("speaker_model_download", { onProgress: channel });
  },
  cancelSpeakerModelDownload: () => call<null>("speaker_model_download_cancel"),
  /** atMs が null なら、録音の「今の位置」に入れる */
  addSection: (sessionId: string, atMs: number | null, title: string) =>
    call<SectionReply>("section_add", { sessionId, atMs, title }),
  renameSection: (sessionId: string, sectionId: string, title: string) =>
    call<number>("section_update", { sessionId, sectionId, title }),
  removeSection: (sessionId: string, sectionId: string) =>
    call<number>("section_remove", { sessionId, sectionId }),
  /** 区切りを、atMs に始まる行の前へ動かす */
  moveSection: (sessionId: string, sectionId: string, atMs: number) =>
    call<number>("section_move", { sessionId, sectionId, atMs }),
  acceptSectionHint: (sessionId: string, atMs: number) =>
    call<SectionReply>("section_hint_accept", { sessionId, atMs }),
  /** 同じ所の候補は、もう出ない */
  declineSectionHint: (sessionId: string, atMs: number) =>
    call<number>("section_hint_decline", { sessionId, atMs }),
  /** 直した行から、ほかの行も直す提案を作る */
  suggestCorrections: (sessionId: string, segmentId: string) =>
    call<CorrectionSuggestion[]>("correction_suggest", { sessionId, segmentId }),
  /** 当てたらどこが変わるか。議事録は変わらない。span が null なら全体 */
  previewCorrection: (sessionId: string, from: string, to: string, span: LineSpan | null) =>
    call<CorrectionPreview>("correction_preview", { sessionId, from, to, span }),
  applyCorrection: (
    sessionId: string,
    from: string,
    to: string,
    span: LineSpan | null,
    excludedSegmentIds: readonly string[]
  ) =>
    call<CorrectionReply>("correction_apply", { sessionId, from, to, span, excludedSegmentIds }),
  /** 一括修正を取り消す */
  removeCorrection: (sessionId: string, ruleId: string) =>
    call<number>("correction_remove", { sessionId, ruleId }),
  dictionary: () => call<DictionaryEntryView[]>("dictionary_list"),
  /** id が null なら新しく足す。録音中の議事録には、すぐ効く */
  saveEntry: (entry: DictionaryEntryInput) =>
    call<DictionaryEntryView>("dictionary_upsert", { entry }),
  deleteEntry: (entryId: string) => call<null>("dictionary_delete", { entryId }),
  /** 今の辞書を、この議事録に当て直す */
  reapplyDictionary: (sessionId: string) => call<ReapplyReply>("dictionary_reapply", { sessionId }),
  /** 今の辞書で、聞き取りからやり直す。自分で直した行は変わらない。新しい文字は1行ずつ届く */
  relisten: (sessionId: string) => call<RelistenReply>("session_relisten", { sessionId }),
  /** 人が直した言葉から作った、辞書の候補 */
  dictionaryCandidates: (sessionId: string) =>
    call<DictionaryCandidate[]>("dictionary_candidates", { sessionId }),
  acceptCandidate: (from: string, to: string) =>
    call<DictionaryEntryView>("dictionary_candidate_accept", { from, to }),
  /** 同じ候補は、もう出ない */
  dismissCandidate: (from: string, to: string) =>
    call<null>("dictionary_candidate_dismiss", { from, to }),
  /** 「出さない」を取り消す */
  restoreCandidate: (from: string, to: string) =>
    call<null>("dictionary_candidate_restore", { from, to }),
  retrySegment: (sessionId: string, segmentId: string) =>
    call<SegmentReply>("segment_retry", { sessionId, segmentId }),
  /** 文を読むモデルを取得する。約束は downloadModel と同じ */
  downloadTextModel: (onProgress: (progress: DownloadProgress) => void) => {
    const channel = new Channel<DownloadProgress>();
    channel.onmessage = onProgress;
    return call<TextModelStatus>("text_model_download", { onProgress: channel });
  },
  cancelTextModelDownload: () => call<null>("text_model_download_cancel"),
  /** 重要な発言を選び始める。この PC の中だけで計算し、結果はこの後の知らせで届く */
  pickHighlights: (sessionId: string) => call<null>("highlight_pick", { sessionId }),
  /** 行を重要な発言に入れるか外す。null なら自動に任せる */
  chooseHighlight: (sessionId: string, segmentId: string, keep: boolean | null) =>
    call<number>("highlight_choose", { sessionId, segmentId, keep }),
  editSummary: (sessionId: string, scope: SummaryScope, text: string) =>
    call<number>("summary_edit", { sessionId, scope, text }),
  /** 自動で作った要約に戻す */
  revertSummary: (sessionId: string, scope: SummaryScope) =>
    call<number>("summary_revert", { sessionId, scope }),
};

interface AppEvents {
  "segment:upserted": SegmentUpserted;
  "session:updated": SessionUpdated;
  "recording:level": RecordingLevel;
  "app:alert": Alert;
  /** 録音中・仕上げ中に、ウィンドウを閉じようとした */
  "app:close-requested": null;
}

/**
 * Rust からの知らせを受け取る。
 *
 * 約束：返した関数を呼ぶと受け取りをやめる。ready は、受け取りが始まった時に終わる
 */
export function onAppEvents(handlers: {
  readonly [Name in keyof AppEvents]?: (payload: AppEvents[Name]) => void;
}): { readonly ready: Promise<void>; readonly stop: () => void } {
  let isStopped = false;
  const names = Object.keys(handlers) as (keyof AppEvents)[];
  const listening = names.map((name) =>
    listen(name, (event) => {
      if (!isStopped) {
        (handlers[name] as (payload: unknown) => void)(event.payload);
      }
    })
  );
  return {
    ready: Promise.all(listening).then(() => undefined),
    stop: () => {
      isStopped = true;
      listening.forEach((one) => void one.then((unlisten) => unlisten()));
    },
  };
}

/** ウィンドウを閉じる。録音中・仕上げ中なら Rust 側が止め、app:close-requested が届く */
export async function closeWindow(): Promise<void> {
  await getCurrentWindow().close();
}

export const minimizeWindow = () => getCurrentWindow().minimize();
export const toggleMaximizeWindow = () => getCurrentWindow().toggleMaximize();

/** ウィンドウが最大になっているかを、変わるたびに知らせる。約束：返した関数を呼ぶとやめる */
export function watchMaximized(onChange: (isMaximized: boolean) => void): () => void {
  let isStopped = false;
  const tell = () =>
    void getCurrentWindow()
      .isMaximized()
      .then((isMaximized) => isStopped || onChange(isMaximized));
  tell();
  const listening = getCurrentWindow().onResized(tell);
  return () => {
    isStopped = true;
    void listening.then((unlisten) => unlisten());
  };
}

export const appVersion = () => getVersion();
