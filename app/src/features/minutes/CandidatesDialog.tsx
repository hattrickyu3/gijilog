import { useEffect, useState } from "react";
import { ArrowRight, BookPlus, CircleCheck, LoaderCircle, Undo2 } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import type { DictionaryCandidate } from "../../generated/DictionaryCandidate";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";

type Answer = "added" | "dismissed";

const keyOf = ({ from, to }: DictionaryCandidate) => `${from}\n${to}`;

/**
 * 自分で直した言葉を、辞書に入れるか決める窓。
 *
 * 約束：「辞書に入れる」を押したものだけが辞書に入る。「出さない」を押したものは、もう出ない
 */
export function CandidatesDialog({
  sessionId,
  isLive,
  onReapply,
  onAnswered,
  onClose,
}: {
  readonly sessionId: string;
  readonly isLive: boolean;
  /** 入れた言葉を、録り終えたこの議事録に当て直す */
  readonly onReapply: () => void;
  readonly onAnswered: () => void;
  readonly onClose: () => void;
}) {
  // 答えた候補も、取り消せるように残す
  const [candidates, setCandidates] = useState<readonly DictionaryCandidate[] | null>(null);
  const [answers, setAnswers] = useState<Readonly<Record<string, Answer>>>({});
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  useEffect(() => {
    minutes
      .dictionaryCandidates(sessionId)
      .then(setCandidates, (reason) => setError(toAppError(reason).message));
  }, [sessionId]);

  async function answer(
    candidate: DictionaryCandidate,
    send: (from: string, to: string) => Promise<unknown>,
    result: Answer | null
  ) {
    setIsBusy(true);
    setError(null);
    try {
      await send(candidate.from, candidate.to);
      setAnswers(({ [keyOf(candidate)]: _, ...others }) =>
        result ? { ...others, [keyOf(candidate)]: result } : others
      );
      onAnswered();
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsBusy(false);
    }
  }

  const hasAdded = Object.values(answers).includes("added");
  return (
    <Dialog title="辞書の候補" isWide onClose={onClose}>
      <p className="help candidates-lead">
        自分で直した言葉です。辞書に入れると、次に同じ間違いが出た時に、自動で正しい表記になります。
      </p>
      {error && <InlineError message={error} />}
      {!candidates && !error && (
        <p className="found-count" role="status">
          <LoaderCircle className="spin" size={18} strokeWidth={1.8} aria-hidden />
          探しています…
        </p>
      )}
      {candidates?.length === 0 && (
        <p>候補はありません。議事録の言葉を直すと、ここに候補が出ます。</p>
      )}
      {candidates && candidates.length > 0 && (
        <ul className="candidates">
          {candidates.map((candidate) => {
            const given = answers[keyOf(candidate)];
            return (
              <li key={keyOf(candidate)}>
                <span className="candidate-words">
                  <span>{candidate.from}</span>
                  <ArrowRight size={18} strokeWidth={1.8} aria-label="を次に直す" />
                  <strong>{candidate.to}</strong>
                  <span className="candidate-lines">{candidate.lines}行で直しました</span>
                </span>
                {given === "added" && (
                  <span className="tag text-ok">
                    <CircleCheck size={18} strokeWidth={2} aria-hidden />
                    辞書に入れました
                  </span>
                )}
                {given === "dismissed" && (
                  <button
                    type="button"
                    className="btn btn-small"
                    disabled={isBusy}
                    onClick={() => void answer(candidate, minutes.restoreCandidate, null)}
                  >
                    <Undo2 size={18} strokeWidth={1.8} aria-hidden />
                    <span>「出さない」を取り消す</span>
                  </button>
                )}
                {!given && (
                  <span className="header-actions">
                    <button
                      type="button"
                      className="btn btn-small"
                      disabled={isBusy}
                      onClick={() => void answer(candidate, minutes.acceptCandidate, "added")}
                    >
                      <BookPlus size={18} strokeWidth={1.8} aria-hidden />
                      <span>辞書に入れる</span>
                    </button>
                    <button
                      type="button"
                      className="btn btn-small"
                      disabled={isBusy}
                      onClick={() => void answer(candidate, minutes.dismissCandidate, "dismissed")}
                    >
                      今後出さない
                    </button>
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {hasAdded && (
        <p className="help">
          {isLive
            ? "入れた言葉は、この録音にもう効いています。"
            : "入れた言葉は、次の録音から効きます。この議事録にも効かせるには、下のボタンを押してください。"}
        </p>
      )}
      <div className="dialog-actions">
        {hasAdded && !isLive && (
          <button type="button" className="btn" onClick={onReapply}>
            この議事録に当て直す
          </button>
        )}
        <button type="button" className="btn btn-main" onClick={onClose}>
          閉じる
        </button>
      </div>
    </Dialog>
  );
}
