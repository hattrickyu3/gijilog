import { useEffect, useState } from "react";
import { LoaderCircle, Mic, Power } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import type { SessionSummary } from "../../generated/SessionSummary";
import { closeWindow, minutes, onAppEvents } from "../../infra/tauriBridge";
import { Dialog } from "./Dialog";
import { InlineError } from "./Notices";

/**
 * 録音中・仕上げ中に閉じようとした時の確認（設計書 6.6）。
 *
 * 約束：「止めて保存して閉じる」は、仕上げまで終わったのを見届けてから閉じる。仕上げている議事録は
 * 画面に出ていないこともあるので、終わったかどうかは Rust 側に任せ、1件終わるたびに閉じてみる
 * （まだ残っていれば Rust 側が止める）。音声ファイルの取り込みも、済むか取りやめになるまで待つ
 */
export function CloseDialog({
  recording,
  isImporting,
  onCancel,
}: {
  /** 今録音している議事録。仕上げを待つだけなら null */
  readonly recording: SessionSummary | null;
  /** 音声ファイルを取り込んでいるか */
  readonly isImporting: boolean;
  readonly onCancel: () => void;
}) {
  const [isWaiting, setIsWaiting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isWaiting) {
      return;
    }
    const tryClose = () => void closeWindow().catch((e) => setError(toAppError(e).message));
    const events = onAppEvents({
      "session:updated": ({ summary }) => {
        if (summary.state === "ready") {
          tryClose();
        }
      },
      // モデルが無くて仕上げが進まないと分かった時は、待っても終わらない。Rust 側も止めない
      "app:alert": tryClose,
    });
    // 受け取りを始める前に終わっていることもある
    events.ready.then(tryClose, (e) => setError(toAppError(e).message));
    return events.stop;
  }, [isWaiting, isImporting]);

  async function stopAndClose() {
    setError(null);
    if (recording) {
      try {
        await minutes.stopRecording(recording.id);
      } catch (reason) {
        setError(toAppError(reason).message);
        return;
      }
    }
    setIsWaiting(true);
  }

  const isRecording = recording !== null && !isWaiting;
  const title = isRecording
    ? "録音中です"
    : isImporting
      ? "音声ファイルを取り込んでいます"
      : "議事録を仕上げています";
  return (
    <Dialog title={title} onClose={onCancel}>
      <p>
        {isWaiting
          ? "残りを文字にして保存しています。終わったら自動で閉じます。"
          : recording
            ? `「${recording.title}」を録音しています。閉じる前に、録音を止めて保存します。`
            : isImporting
              ? "取り込んで、全部を文字にし終わるまで待ってから閉じます。"
              : "残りを文字にしています。終わるまで待ってから閉じます。"}
      </p>
      {error && <InlineError message={error} />}
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onCancel}>
          {isRecording && <Mic size={18} strokeWidth={1.8} aria-hidden />}
          <span>{isRecording ? "録音を続ける" : "閉じるのをやめる"}</span>
        </button>
        <button
          type="button"
          className="btn btn-main"
          disabled={isWaiting}
          onClick={() => void stopAndClose()}
        >
          {isWaiting ? (
            <LoaderCircle className="spin" size={18} strokeWidth={1.8} aria-hidden />
          ) : (
            <Power size={18} strokeWidth={1.8} aria-hidden />
          )}
          <span>{isRecording ? "止めて保存して閉じる" : "終わったら閉じる"}</span>
        </button>
      </div>
    </Dialog>
  );
}
