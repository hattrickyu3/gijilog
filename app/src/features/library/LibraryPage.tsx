import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { ArrowRight, FileText, History, LoaderCircle, Lock, Search, X } from "lucide-react";

import { groupByWeek, localNow, momentOf } from "../../domain/calendar";
import { canImport, formatBytes, listState, searchSessions, updateList } from "../../domain/library";
import { formatClock, toAppError } from "../../domain/minutesDisplay";
import type { Bootstrap } from "../../generated/Bootstrap";
import type { SessionSummary } from "../../generated/SessionSummary";
import type { SessionView } from "../../generated/SessionView";
import { isPhone, THIS_DEVICE } from "../../infra/platform";
import { minutes, onAppEvents } from "../../infra/tauriBridge";
import { LiveClock } from "../minutes/LiveClock";
import { InlineError } from "../shell/Notices";
import { AudioImportControl } from "./AudioImportControl";
import { DeleteDialog } from "./DeleteDialog";
import { Preview } from "./Preview";
import { RenameDialog } from "./RenameDialog";
import { StartButton } from "./StartButton";
import type { AudioImport } from "./useAudioImport";

/** S2 録音の一覧。録音を始め、過去の録音を探して開く */
export function LibraryPage({
  bootstrap,
  recording,
  recoveredIds,
  audioImport,
  query,
  chosenId,
  onChoose,
  onStarted,
  onOpen,
  onDeleted,
  onSettings,
  onDismissRecovered,
}: {
  readonly bootstrap: Bootstrap;
  /** 今録音しているもの。無ければ null */
  readonly recording: SessionSummary | null;
  /** この起動で復旧した議事録 */
  readonly recoveredIds: readonly string[];
  readonly audioImport: AudioImport;
  /** 上の帯で探している言葉 */
  readonly query: string;
  /** 選んでいる録音。一覧へ戻ってきた時も、同じものを選んでおく */
  readonly chosenId: string | null;
  readonly onChoose: (sessionId: string) => void;
  readonly onStarted: (view: SessionView) => void;
  readonly onOpen: (sessionId: string) => void;
  readonly onDeleted: (sessionId: string) => void;
  readonly onSettings: () => void;
  readonly onDismissRecovered: () => void;
}) {
  const [list, setList] = useState<readonly SessionSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<SessionSummary | null>(null);
  const [deleting, setDeleting] = useState<SessionSummary | null>(null);
  const [usedBytes, setUsedBytes] = useState<number | null>(null);
  const rows = useRef<HTMLDivElement>(null);

  useEffect(() => {
    // 先に知らせを受け取り始めてから読む。読む間に届いた変更も、番号で新しい方が残る
    let waiting: SessionSummary[] = [];
    let isLoaded = false;
    const events = onAppEvents({
      "session:updated": ({ summary }) => {
        if (!isLoaded) {
          waiting.push(summary);
        }
        setList((shown) => shown && updateList(shown, summary));
      },
    });
    let isCurrent = true;
    events.ready.then(minutes.listSessions).then(
      (found) => {
        if (isCurrent) {
          isLoaded = true;
          setList(waiting.reduce<SessionSummary[]>(updateList, found));
          waiting = [];
        }
      },
      (reason) => isCurrent && setError(toAppError(reason).message)
    );
    return () => {
      isCurrent = false;
      events.stop();
    };
  }, []);

  // 件数か、書き出しの済んだ数が変わった時だけ、数え直す。数えられなくても、録音には関わらない
  const saved = list?.filter((one) => one.exportStatus.type === "saved").length;
  useEffect(() => {
    if (list) {
      minutes.storageUsed().then(setUsedBytes, () => setUsedBytes(null));
    }
  }, [list?.length, saved]);

  const recovered = (list ?? []).filter((one) => recoveredIds.includes(one.id));
  const found = searchSessions(list ?? [], query);
  // 選んでいたものが無い時は、いちばん上を選ぶ
  const chosen = found.find((one) => one.id === chosenId) ?? found[0];

  function move(event: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const next = step && chosen && found[found.indexOf(chosen) + step];
    if (step) {
      event.preventDefault();
    }
    if (next) {
      onChoose(next.id);
      rows.current?.querySelector<HTMLElement>(`[data-id="${next.id}"]`)?.focus();
    }
  }

  return (
    <div className="listing">
      <div className="top">
        {recording ? (
          <div className="top-live">
            <LiveClock summary={recording} />
            <button type="button" className="btn btn-main" onClick={() => onOpen(recording.id)}>
              録音の画面へ
              <ArrowRight size={18} strokeWidth={1.9} aria-hidden />
            </button>
          </div>
        ) : (
          <StartButton
            bootstrap={bootstrap}
            onStarted={onStarted}
            onError={setError}
            onSettings={onSettings}
          />
        )}
        {(audioImport.running || !recording) && (
          <AudioImportControl audioImport={audioImport} isReady={canImport(bootstrap)} />
        )}
        <h1>
          録音{list && <span>{found.length}件</span>}
        </h1>
      </div>

      {recovered.length > 0 && (
        <div className="notice" role="status">
          <History size={18} strokeWidth={2} aria-hidden />
          <span>
            前回の録音が途中で止まったため、音声と文字を復旧しました：
            {recovered.map((one) => `「${one.title}」`).join("")}
          </span>
          <button
            type="button"
            className="btn-icon"
            aria-label="この知らせを閉じる"
            title="閉じる"
            onClick={onDismissRecovered}
          >
            <X size={18} strokeWidth={1.8} aria-hidden />
          </button>
        </div>
      )}
      {error && <InlineError message={error} />}

      <div className="cols">
        <div className="list">
          <div className="row-grid list-head" aria-hidden>
            <span>日時</span>
            <span>名前</span>
            <span className="row-length">長さ</span>
          </div>
          {!list && !error && (
            <p className="none" role="status">
              <LoaderCircle className="spin" size={26} strokeWidth={1.8} aria-hidden />
              一覧を読み込んでいます…
            </p>
          )}
          {list?.length === 0 && (
            <p className="none">
              <FileText size={26} strokeWidth={1.8} aria-hidden />
              まだ録音がありません。
              <br />
              録音を始めるか、音声ファイルを取り込むと、ここに並びます。
            </p>
          )}
          {list && list.length > 0 && found.length === 0 && (
            <p className="none" role="status">
              <Search size={26} strokeWidth={1.8} aria-hidden />
              当てはまる録音がありません。
              <br />
              言葉を短くすると見つかりやすくなります。
            </p>
          )}
          <div ref={rows} onKeyDown={move}>
            {groupByWeek(found, localNow(new Date())).map((group) => (
              <section key={group.items[0].id} aria-label={group.name}>
                <h2 className="group-name">{group.name}</h2>
                {group.items.map((summary) => (
                  <LibraryRow
                    key={summary.id}
                    summary={summary}
                    isChosen={summary === chosen}
                    // スマホには右の欄が無いので、1回押せば開く
                    onChoose={() => (isPhone ? onOpen : onChoose)(summary.id)}
                    onOpen={() => onOpen(summary.id)}
                  />
                ))}
              </section>
            ))}
          </div>
        </div>
        <aside className="pv" aria-label="選んだ録音の内容">
          {chosen && !isPhone && (
            <Preview
              key={chosen.id}
              summary={chosen}
              onOpen={() => onOpen(chosen.id)}
              onRename={() => setRenaming(chosen)}
              onDelete={() => setDeleting(chosen)}
            />
          )}
        </aside>
      </div>

      <footer className="stat">
        <span>
          <Lock size={15} strokeWidth={1.9} aria-hidden />
          録音と文字起こしは、{THIS_DEVICE}の中だけで行います
        </span>
        {usedBytes !== null && (
          <span title="アプリの中の記録と、書き出した音声と議事録の合計です">
            録音の使用量 {formatBytes(usedBytes)}
          </span>
        )}
      </footer>

      {renaming && (
        <RenameDialog
          summary={renaming}
          onRenamed={(next) => setList((shown) => shown && updateList(shown, next))}
          onClose={() => setRenaming(null)}
        />
      )}
      {deleting && (
        <DeleteDialog
          summary={deleting}
          onDeleted={(id) => {
            setList((shown) => shown && shown.filter((one) => one.id !== id));
            onDeleted(id);
          }}
          onClose={() => setDeleting(null)}
        />
      )}
    </div>
  );
}

/** 録音1件。押すと右に中身が出て、2回続けて押すか Enter で開く */
function LibraryRow({
  summary,
  isChosen,
  onChoose,
  onOpen,
}: {
  readonly summary: SessionSummary;
  readonly isChosen: boolean;
  readonly onChoose: () => void;
  readonly onOpen: () => void;
}) {
  const at = momentOf(summary.createdAt);
  const { label, tone } = listState(summary);
  return (
    <button
      type="button"
      className="row row-grid"
      data-id={summary.id}
      aria-pressed={isChosen}
      onClick={onChoose}
      onDoubleClick={onOpen}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          onOpen();
        }
      }}
    >
      <span className="row-day">
        {at ? (
          <>
            <b>{at.day}</b>
            {at.weekday}
            <span>{at.time}</span>
          </>
        ) : (
          "―"
        )}
      </span>
      <span className="row-title">
        <b>{summary.title}</b>
        {/* 保存まで済んだ録音がほとんどなので、そうでない時だけ書く */}
        {tone !== "ok" && <span className={`row-state row-state-${tone}`}>{label}</span>}
      </span>
      <span className="row-length">{formatClock(summary.durationMs)}</span>
    </button>
  );
}
