import { useEffect, useState } from "react";
import { BookOpenText, Send } from "lucide-react";

import { readLine } from "../../domain/aiLink";
import type { LoadedSession } from "../../domain/liveSession";
import { formatWhen, summaryOf } from "../../domain/notes";
import type { AiReadView } from "../../generated/AiReadView";
import { minutes } from "../../infra/tauriBridge";
import { SummaryBlock, type SummaryActions } from "./SummaryBlock";

/** 本文の前に置く要約と、AI に読まれた記録。前の版で外へ送った記録も、あれば出す。何も無ければ、何も出さない */
export function NotesPanel({
  session,
  actions,
}: {
  readonly session: LoadedSession;
  readonly actions: SummaryActions;
}) {
  const { summary, summaries, sentTexts, readOnly } = session;
  const reads = useAiReads(summary.id, summary.rev);
  const whole = summaryOf(summaries, { type: "whole" });
  const head = summaryOf(summaries, { type: "head" });
  return (
    <>
      {whole && (
        <SummaryBlock title="全体の要約" summary={whole} canChange={!readOnly} actions={actions} />
      )}
      {reads.length > 0 && (
        <details className="sent-texts">
          <summary>
            <BookOpenText size={16} strokeWidth={1.8} aria-hidden />
            AI が読んだ記録（{reads.length}件）
          </summary>
          <ul>
            {reads.map((read, at) => (
              <li key={at}>{readLine(read)}</li>
            ))}
          </ul>
        </details>
      )}
      {sentTexts.length > 0 && (
        <details className="sent-texts">
          <summary>
            <Send size={16} strokeWidth={1.8} aria-hidden />
            外へ文字を送った記録（{sentTexts.length}件）
          </summary>
          <ul>
            {sentTexts.map((sent) => (
              <li key={sent.at}>
                {formatWhen(sent.at)}　{sent.company}（{sent.model}）へ、
                {sent.chars.toLocaleString("ja-JP")}字を{sent.requests}回に分けて
              </li>
            ))}
          </ul>
        </details>
      )}
      {head && (
        <SummaryBlock
          title="最初の区切りより前の要約"
          summary={head}
          canChange={!readOnly}
          actions={actions}
        />
      )}
    </>
  );
}

/** AI に読まれた記録。読まれても議事録は変わらず、知らせも来ないので、この画面に戻った時にも取り直す */
function useAiReads(sessionId: string, rev: number): readonly AiReadView[] {
  const [reads, setReads] = useState<readonly AiReadView[]>([]);
  useEffect(() => {
    // 記録を読めなくても、議事録は読めるので黙っておく
    const refresh = () => void minutes.aiReads(sessionId).then(setReads, () => undefined);
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [sessionId, rev]);
  return reads;
}
