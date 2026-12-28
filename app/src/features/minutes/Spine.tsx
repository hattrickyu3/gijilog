import type { CSSProperties } from "react";

import type { LoadedSession } from "../../domain/liveSession";
import { formatClock } from "../../domain/minutesDisplay";
import { ticksOf, topicAt, type Topic } from "../../domain/outline";
import type { HighlightView } from "../../generated/HighlightView";
import { useElapsed } from "./LiveClock";
import { useSeenMs, type SeenPlace } from "./seenPlace";

const NOTE_RECORDING = "話題の区切りと見出しは、停止したあとに付きます。";
const NOTE_FINALIZING = "話題の区切りと見出しは、全部が文字になると付きます。";

/** 時間の柱。録音1本を縦の帯で表し、目次と現在地を兼ねる */
export function Spine({
  topics,
  highlights,
  place,
  onGo,
}: {
  readonly topics: readonly Topic[];
  readonly highlights: readonly HighlightView[];
  readonly place: SeenPlace;
  readonly onGo: (topic: Topic) => void;
}) {
  const current = topicAt(topics, useSeenMs(place));
  return (
    <nav className="spine" aria-label="話題の区切り">
      <h2>話題の区切り</h2>
      <div className="pil">
        {topics.map((topic, index) => {
          const length = Math.max(1, topic.endMs - topic.atMs);
          const marks = highlights.filter(
            ({ atMs }) => topic.atMs <= atMs && (atMs < topic.endMs || index === topics.length - 1)
          );
          return (
            <button
              key={topic.atMs}
              type="button"
              style={{ "--g": length / 1000 } as CSSProperties}
              aria-current={index === current}
              title={`${formatClock(topic.atMs)} ${topic.heading}`}
              onClick={() => onGo(topic)}
            >
              <span className="pil-bar" aria-hidden>
                {marks.map(({ segmentId, atMs }) => (
                  <u
                    key={segmentId}
                    style={{ top: `${Math.min(98, ((atMs - topic.atMs) / length) * 100)}%` }}
                  />
                ))}
              </span>
              <span className="pil-text">
                <time>{formatClock(topic.atMs)}</time>
                {topic.kind === "hint" && <small className="maybe">候補</small>}
                <span>{topic.heading}</span>
              </span>
            </button>
          );
        })}
      </div>
    </nav>
  );
}

/** 録音中と仕上げ中の柱。まだ割れていない1本で、目盛りと「いま」（仕上げ中は終わりの時刻）だけを出す */
export function LiveSpine({
  summary,
  isEmpty,
}: {
  readonly summary: LoadedSession["summary"];
  /** まだ何も聞き取っていないか */
  readonly isEmpty: boolean;
}) {
  const elapsed = Math.floor(useElapsed(summary) / 1000) * 1000;
  const isFinalizing = summary.state === "finalizing";
  const note = isFinalizing ? NOTE_FINALIZING : NOTE_RECORDING;
  const now = `${formatClock(elapsed)}${isFinalizing ? "" : " いま"}`;
  return (
    <aside className="spine" aria-label="ここまでの流れ">
      <h2>ここまでの流れ</h2>
      {isEmpty ? (
        <div className="born">
          <i aria-hidden />
          <span>{now}</span>
          <p>{note}</p>
        </div>
      ) : (
        <div className="flow">
          <span className="flow-bar" aria-hidden />
          <div className="ticks">
            {ticksOf(elapsed).map((ms) => (
              <span key={ms} style={{ top: `${elapsed === 0 ? 0 : (ms / elapsed) * 100}%` }}>
                {formatClock(ms)}
              </span>
            ))}
            <span className="tick-now">{now}</span>
            <p>{note}</p>
          </div>
        </div>
      )}
    </aside>
  );
}
