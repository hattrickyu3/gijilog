import { FileAudio, X } from "lucide-react";

import type { AudioImport } from "./useAudioImport";

/**
 * 音声ファイルを取り込むボタン。取り込んでいる間は、進み具合と、取りやめるボタンになる。
 *
 * 約束：モデルか保存先が足りない時は押せない（何が足りないかは、隣の録音のボタンが書く）
 */
export function AudioImportControl({
  audioImport: { running, start, cancel },
  isReady,
}: {
  readonly audioImport: AudioImport;
  readonly isReady: boolean;
}) {
  if (!running || running.percent === null) {
    return (
      <button
        type="button"
        className="btn"
        title="録音してある wav・mp3・m4a のファイルを、議事録にします"
        disabled={!isReady || running !== null}
        onClick={start}
      >
        <FileAudio size={18} strokeWidth={1.9} aria-hidden />
        音声ファイルを取り込む
      </button>
    );
  }
  // 写し終えた後も、長い音声では、話の切れ目を探すのに数秒かかる
  const label =
    running.percent === 100 ? "話の切れ目を調べています…" : `音声を取り込み中 ${running.percent}%`;
  return (
    <div className="importing">
      <progress aria-label="音声ファイルの取り込み" value={running.percent} max={100} />
      <span className="importing-label">{label}</span>
      <button type="button" className="btn btn-small" disabled={running.isCancelling} onClick={cancel}>
        <X size={18} strokeWidth={1.8} aria-hidden />
        {running.isCancelling ? "取りやめています…" : "取りやめる"}
      </button>
    </div>
  );
}
