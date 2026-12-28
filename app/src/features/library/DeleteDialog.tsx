import { useState } from "react";
import { CircleAlert, Trash2 } from "lucide-react";

import { wouldLoseEverything } from "../../domain/library";
import { toAppError } from "../../domain/minutesDisplay";
import type { SessionSummary } from "../../generated/SessionSummary";
import { isPhone } from "../../infra/platform";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";

/** 議事録を消す前の確認。保存先に写しが無い時は、すべて失われることを伝える */
export function DeleteDialog({
  summary,
  onDeleted,
  onClose,
}: {
  readonly summary: SessionSummary;
  readonly onDeleted: (sessionId: string) => void;
  readonly onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);

  async function remove() {
    setIsBusy(true);
    setError(null);
    try {
      await minutes.deleteSession(summary.id);
      onDeleted(summary.id);
      onClose();
    } catch (reason) {
      setError(toAppError(reason).message);
      setIsBusy(false);
    }
  }

  return (
    <Dialog title={`「${summary.title}」を消しますか`} onClose={onClose}>
      {!isPhone && wouldLoseEverything(summary) ? (
        <p className="delete-warning">
          <CircleAlert className="text-error" size={18} strokeWidth={2} aria-hidden />
          <strong>
            この録音は、まだ保存先に書き出せていません。消すと、音声も文字も失われます。元に戻せません。
          </strong>
        </p>
      ) : (
        <p>
          {isPhone
            ? "音声も文字も、アプリの中から全部消します。残したい時は、先に「端末に保存」か「共有」で取り出してください。元に戻せません。"
            : "アプリ内の記録を消します。保存先の議事録.md と音声.wav は残ります。元に戻せません。"}
        </p>
      )}
      {error && <InlineError message={error} />}
      <div className="dialog-actions">
        <button type="button" className="btn" autoFocus onClick={onClose}>
          やめる
        </button>
        <button
          type="button"
          className="btn btn-danger"
          disabled={isBusy}
          onClick={() => void remove()}
        >
          <Trash2 size={18} strokeWidth={1.8} aria-hidden />
          <span>消す</span>
        </button>
      </div>
    </Dialog>
  );
}
