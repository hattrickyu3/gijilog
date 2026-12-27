import { useState } from "react";
import {
  Check,
  CircleAlert,
  Heading,
  Hourglass,
  LoaderCircle,
  Lock,
  Sparkles,
} from "lucide-react";

import { formatClock, toAppError } from "../../domain/minutesDisplay";
import type { SummaryScope } from "../../generated/SummaryScope";
import type { SummaryView } from "../../generated/SummaryView";

/** 要約の長さの上限。Rust 側（MAX_SUMMARY_CHARS）と同じ */
const MAX_SUMMARY = 10_000;

/** 要約に対してできること。保存に失敗したら例外を投げる */
export interface SummaryActions {
  readonly editSummary: (scope: SummaryScope, text: string) => Promise<unknown>;
  readonly revertSummary: (scope: SummaryScope) => Promise<unknown>;
  readonly showLine: (ms: number) => void;
}

/** 要約1つ。自動で作ったものか、自分で直したものかを、見出しの印で示す */
export function SummaryBlock({
  title,
  summary,
  canChange,
  actions,
  onUseTitle,
}: {
  readonly title: string;
  readonly summary: SummaryView;
  readonly canChange: boolean;
  readonly actions: SummaryActions;
  /** 題名の案を区切りの題名にする。渡さなければ、案を出さない（全体の案は、保存の時に議事録の題名になる） */
  readonly onUseTitle?: (title: string) => void;
}) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const { scope, points, isEdited, isOld, titleIdea, company, model } = summary;
  // つないだ AI は、相手の名前だけ。前の版の要約は、会社とモデルの名前
  const writer = company === null ? model.replace(/[a-z]$/i, "$& ") : ` ${company} の ${model} `;

  async function save(action: () => Promise<unknown>) {
    setIsBusy(true);
    setError(null);
    try {
      await action();
      setText(null);
    } catch (reason) {
      // 打った文字は、保存できるまで欄に残す
      setError(toAppError(reason).message);
    } finally {
      setIsBusy(false);
    }
  }

  return (
    <section className="note" aria-label={title}>
      <header className="note-header">
        <h3 className="note-title">
          {isEdited ? (
            <Lock size={18} strokeWidth={2} aria-hidden />
          ) : (
            <Sparkles size={18} strokeWidth={1.8} aria-hidden />
          )}
          {title}
        </h3>
        {isOld && (
          <span
            className="tag text-warn"
            title="この要約を作った後で、本文が変わりました。「AI に要約を頼む」で作り直せます"
          >
            <Hourglass size={18} strokeWidth={2} aria-hidden />
            古い要約
          </span>
        )}
        {canChange && text === null && (
          <span className="note-tools">
            {isEdited && (
              <button
                type="button"
                className="btn btn-small"
                disabled={isBusy}
                onClick={() => void save(() => actions.revertSummary(scope))}
              >
                自動の要約に戻す
              </button>
            )}
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => setText(points.map((point) => point.text).join("\n"))}
            >
              直す
            </button>
          </span>
        )}
      </header>

      {text === null ? (
        <ul className="summary-points">
          {points.map((point, at) => (
            <li key={at}>
              <span>{point.text}</span>
              {!isEdited &&
                (point.evidenceMs.length > 0 ? (
                  point.evidenceMs.map((ms) => (
                    <button
                      key={ms}
                      type="button"
                      className="evidence"
                      title="もとになった行を見る"
                      onClick={() => actions.showLine(ms)}
                    >
                      {formatClock(ms)}
                    </button>
                  ))
                ) : (
                  <span className="evidence-none">
                    <CircleAlert size={16} strokeWidth={2} aria-hidden />
                    根拠の行なし
                  </span>
                ))}
            </li>
          ))}
        </ul>
      ) : (
        <form
          className="summary-edit"
          onSubmit={(e) => {
            e.preventDefault();
            void save(() => actions.editSummary(scope, text));
          }}
        >
          <textarea
            className="line-text line-input"
            aria-label={`${title}を直す。1行が1項目になります`}
            value={text}
            maxLength={MAX_SUMMARY}
            autoFocus
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && !e.nativeEvent.isComposing) {
                setText(null);
                setError(null);
              }
            }}
          />
          <span className="note-tools">
            <span className="line-hint">1行が1項目になります</span>
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => {
                setText(null);
                setError(null);
              }}
            >
              やめる
            </button>
            <button
              type="submit"
              className="btn btn-small"
              disabled={isBusy || text.trim() === ""}
            >
              {isBusy ? (
                <LoaderCircle className="spin" size={18} strokeWidth={1.8} aria-hidden />
              ) : (
                <Check size={18} strokeWidth={1.8} aria-hidden />
              )}
              <span>{isBusy ? "保存しています…" : "保存する"}</span>
            </button>
          </span>
        </form>
      )}

      {error && (
        <p className="note-state text-error" role="alert">
          <CircleAlert size={18} strokeWidth={2} aria-hidden />
          まだ保存できていません：{error}
        </p>
      )}
      {onUseTitle && titleIdea && (
        <p className="note-state">
          <Heading size={18} strokeWidth={1.8} aria-hidden />
          題名の案：「{titleIdea}」
          <button
            type="button"
            className="btn btn-small"
            onClick={() => onUseTitle(titleIdea)}
          >
            題名にする
          </button>
        </p>
      )}
      {isEdited && (
        <p className="note-about">自分で直した要約です。もとは{writer}が作りました。</p>
      )}
    </section>
  );
}
