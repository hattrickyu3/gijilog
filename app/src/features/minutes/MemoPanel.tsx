import { useEffect, useRef, useState } from "react";
import { PenLine, Plus, Trash2 } from "lucide-react";

import { formatClock } from "../../domain/minutesDisplay";
import type { MemoView } from "../../generated/MemoView";
import type { SessionSummary } from "../../generated/SessionSummary";
import { useElapsed } from "./LiveClock";
import { useSeenMs, type SeenPlace } from "./seenPlace";

/** メモの長さの上限。Rust 側（MAX_MEMO_CHARS）と同じ */
const MAX_MEMO = 2000;

/** 自分のメモ。本文とは別に、時刻を付けて残す。要約のために外へ送る中身には入らない */
export function MemoPanel({
  memos,
  summary,
  isLive,
  canChange,
  place,
  onShow,
  onAdd,
  onRemove,
}: {
  readonly memos: readonly MemoView[];
  readonly summary: SessionSummary;
  readonly isLive: boolean;
  readonly canChange: boolean;
  readonly place: SeenPlace;
  /** 本文の、その時刻の所を見せる */
  readonly onShow: (ms: number) => void;
  /** atMs が null なら録音の今の位置。足した番号を返す。保存できなければ例外を投げる */
  readonly onAdd: (atMs: number | null, text: string) => Promise<string>;
  readonly onRemove: (memo: MemoView) => void;
}) {
  const [addedId, setAddedId] = useState<string | null>(null);
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (addedId) {
      list.current
        ?.querySelector(`[data-memo="${addedId}"]`)
        ?.scrollIntoView({ block: "nearest" });
    }
  }, [addedId, memos]);

  return (
    <aside className="memo" aria-label="自分のメモ">
      <h2>
        <PenLine size={18} strokeWidth={1.9} aria-hidden />
        自分のメモ
      </h2>
      <ul ref={list}>
        {memos.map((memo) => (
          <li key={memo.id} data-memo={memo.id} className={memo.id === addedId ? "memo-new" : ""}>
            <button
              type="button"
              className="memo-time"
              title="本文のこの時刻の所を見る"
              onClick={() => onShow(memo.atMs)}
            >
              {formatClock(memo.atMs)}
            </button>
            {canChange && (
              <button
                type="button"
                className="btn-icon memo-remove"
                aria-label={`${formatClock(memo.atMs)}のメモを消す`}
                title="このメモを消す"
                onClick={() => onRemove(memo)}
              >
                <Trash2 size={16} strokeWidth={1.8} aria-hidden />
              </button>
            )}
            {memo.text}
          </li>
        ))}
      </ul>
      {canChange && (
        <MemoForm
          time={isLive ? <Now summary={summary} /> : <Seen place={place} />}
          onAdd={async (text) => setAddedId(await onAdd(isLive ? null : place.get(), text))}
        />
      )}
    </aside>
  );
}

const Now = ({ summary }: { readonly summary: SessionSummary }) => formatClock(useElapsed(summary));
const Seen = ({ place }: { readonly place: SeenPlace }) => formatClock(useSeenMs(place));

/** 約束：保存できるまで、打った文字を欄に残す。空のメモは送らない */
function MemoForm({
  time,
  onAdd,
}: {
  readonly time: React.ReactNode;
  readonly onAdd: (text: string) => Promise<void>;
}) {
  const [text, setText] = useState("");
  const [isBusy, setIsBusy] = useState(false);
  const input = useRef<HTMLTextAreaElement>(null);

  async function add() {
    if (text.trim() === "") {
      input.current?.focus();
      return;
    }
    if (isBusy) {
      return;
    }
    setIsBusy(true);
    try {
      await onAdd(text.trim());
      setText("");
    } catch {
      // 理由は、呼んだ側が画面に出す
    } finally {
      setIsBusy(false);
    }
  }

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void add();
      }}
    >
      <textarea
        ref={input}
        aria-label="メモを書く"
        placeholder="ここにメモを書く"
        title="Ctrl+Enter でも追加できます"
        maxLength={MAX_MEMO}
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter" && event.ctrlKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            void add();
          }
        }}
      />
      <div>
        <span>
          時刻 <b>{time}</b>
        </span>
        <button type="submit" className="btn" disabled={isBusy}>
          <Plus size={18} strokeWidth={1.9} aria-hidden />
          追加
        </button>
      </div>
    </form>
  );
}
