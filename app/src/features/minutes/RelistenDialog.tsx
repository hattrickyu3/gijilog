import { useState } from "react";
import { Ear } from "lucide-react";

import { toAppError, type RelistenPlan } from "../../domain/minutesDisplay";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";

/** 聞き取りからやり直す前の確かめ。何が変わり、何が残るかを見せる */
export function RelistenDialog({
  sessionId,
  plan,
  usesDictionary,
  onStarted,
  onClose,
}: {
  readonly sessionId: string;
  readonly plan: RelistenPlan;
  /** 辞書の言葉を聞き取りにも使う設定か */
  readonly usesDictionary: boolean;
  readonly onStarted: (lineCount: number) => void;
  readonly onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);

  async function start() {
    setIsBusy(true);
    setError(null);
    try {
      onStarted((await minutes.relisten(sessionId)).lineCount);
    } catch (reason) {
      setError(toAppError(reason).message);
      setIsBusy(false);
    }
  }

  return (
    <Dialog title={`${plan.lines}行を聞き取りからやり直しますか`} onClose={onClose}>
      <p>
        {usesDictionary
          ? "今の辞書の言葉を手がかりにして、音声を聞き直します。"
          : "辞書の言葉を聞き取りに使わない設定なので、ふつうに聞き直します。使うには、先に設定でオンにしてください。"}
        新しい文字が届くまで、今の文字を出しておきます。
      </p>
      <p>
        {plan.kept > 0 && `自分で直した${plan.kept}行は変わりません。`}
        変わった行を、まとめて前の文字に戻すことはできません。
      </p>
      {error && <InlineError message={error} />}
      <div className="dialog-actions">
        <button type="button" className="btn" autoFocus onClick={onClose}>
          やめる
        </button>
        <button
          type="button"
          className="btn btn-main"
          disabled={isBusy}
          onClick={() => void start()}
        >
          <Ear size={18} strokeWidth={1.8} aria-hidden />
          <span>やり直す</span>
        </button>
      </div>
    </Dialog>
  );
}
