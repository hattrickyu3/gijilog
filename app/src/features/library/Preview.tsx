import { useEffect, useState } from "react";
import { Download, FileText, FolderOpen, Pencil, Trash2 } from "lucide-react";

import { startedAt } from "../../domain/calendar";
import { formatClock, isOpenForRecording, toAppError } from "../../domain/minutesDisplay";
import { topicsOf } from "../../domain/outline";
import { speakersOf } from "../../domain/speakers";
import type { SessionSummary } from "../../generated/SessionSummary";
import type { SessionView } from "../../generated/SessionView";
import { minutes } from "../../infra/tauriBridge";
import { Menu } from "../shell/Menu";
import { InlineError } from "../shell/Notices";

/** 上下キーで続けて動かした時に、通り過ぎた録音まで読まないための間（ミリ秒） */
const READ_DELAY_MS = 90;

/** 選んだ録音の中身。話題の並びを見て、開くかどうかを決める */
export function Preview({
  summary,
  onOpen,
  onRename,
  onDelete,
}: {
  readonly summary: SessionSummary;
  readonly onOpen: () => void;
  readonly onRename: () => void;
  readonly onDelete: () => void;
}) {
  const [view, setView] = useState<SessionView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const { id, rev, state } = summary;
  const isReady = state === "ready";
  const isLive = isOpenForRecording(state);

  useEffect(() => {
    let isCurrent = true;
    // 録音中は変更が次々に届く。中身は録音の画面で見るので、読み直さない
    const timer = isLive
      ? undefined
      : setTimeout(() => {
          minutes.session(id).then(
            (found) => {
              if (isCurrent) {
                setView(found);
                setError(null);
              }
            },
            (reason) => isCurrent && setError(toAppError(reason).message)
          );
        }, READ_DELAY_MS);
    return () => {
      isCurrent = false;
      clearTimeout(timer);
    };
  }, [id, rev, isLive]);

  const topics = view ? topicsOf(view, view.durationMs) : [];
  const speakers = view ? speakersOf(view.segments).speakers.length : 0;

  async function run(action: () => Promise<string | null>) {
    setError(null);
    setSaid(null);
    setIsBusy(true);
    try {
      setSaid(await action());
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsBusy(false);
    }
  }

  const exportFiles = () =>
    run(async () => {
      const status = await minutes.exportSession(id, "ask");
      switch (status.type) {
        case "failed":
          throw status.error;
        case "conflict":
          setError(
            "議事録.md がアプリの外で変更されています。全文を開いて、どちらを残すか選んでください。"
          );
          return null;
        default:
          return "議事録.md と音声.wav を書き出しました";
      }
    });

  const notReady = isLive ? "録音を止めてから使えます" : "仕上げが終わってから使えます";
  const isLocked = isBusy || view?.readOnly === true;
  return (
    <article key={id}>
      <div className="pv-head">
        <h2>{summary.title}</h2>
        <p>
          <span>{startedAt(summary.createdAt)}</span>
          {!isLive && <span>{formatClock(summary.durationMs)}</span>}
          {speakers > 0 && <span>話者{speakers}人</span>}
          {summary.courseName && <span className="pv-course">{summary.courseName}</span>}
        </p>
      </div>
      <div className="pv-body">
        {error && <InlineError message={error} />}
        {said && (
          <p className="pv-note" role="status">
            {said}
          </p>
        )}
        {isLive ? (
          <p className="pv-note">録音中です。話題の区切りと見出しは、停止したあとに付きます。</p>
        ) : topics.length > 0 ? (
          <>
            <h3>話題の区切り</h3>
            <ol>
              {topics.map((topic) => (
                <li key={topic.atMs}>
                  <time>{formatClock(topic.atMs)}</time>
                  <span>
                    {topic.heading || "（見出しはまだありません）"}
                    {topic.kind === "hint" && <small className="maybe">候補</small>}
                  </span>
                </li>
              ))}
            </ol>
          </>
        ) : (
          view && <p className="pv-note">文字になった行はありません。</p>
        )}
      </div>
      <div className="pv-foot">
        <button type="button" className="btn pv-open" onClick={onOpen}>
          <FileText size={18} strokeWidth={1.9} aria-hidden />
          {isLive ? "録音の画面へ" : "全文を開く"}
        </button>
        <Menu
          label="そのほかの操作"
          opens="up"
          items={[
            {
              key: "rename",
              label: "名前と授業名を変える",
              Icon: Pencil,
              isDisabled: isLocked,
              onChoose: onRename,
            },
            {
              key: "export",
              label: "ファイルに書き出す",
              Icon: Download,
              about: isReady ? "議事録.md と音声.wav を、保存先に書き出します" : notReady,
              isDisabled: !isReady || isLocked,
              onChoose: () => void exportFiles(),
            },
            {
              key: "folder",
              label: "フォルダを開く",
              Icon: FolderOpen,
              about: isReady ? undefined : notReady,
              isDisabled: !isReady || isBusy,
              onChoose: () =>
                void run(async () => {
                  await minutes.openFolder(id);
                  return null;
                }),
            },
            {
              key: "delete",
              label: "この録音を削除…",
              Icon: Trash2,
              about: isReady ? undefined : notReady,
              startsGroup: true,
              isDisabled: !isReady || isBusy,
              onChoose: onDelete,
            },
          ]}
        />
      </div>
    </article>
  );
}
