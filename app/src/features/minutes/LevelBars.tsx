import { useEffect, useState } from "react";

import { pushLevel } from "../../domain/minutesDisplay";
import type { RecordingLevel } from "../../infra/tauriBridge";

/** 少し前から今までの音量の並び。右端が今。声が届いているかを、ひと目で分かるようにする */
export function LevelBars({
  level,
  label,
}: {
  /** 届いた音量の知らせ。まだ無ければ null */
  readonly level: RecordingLevel | null;
  readonly label: string;
}) {
  const [history, setHistory] = useState<readonly number[]>(() => pushLevel([], 0));
  useEffect(() => {
    if (level) {
      setHistory((shown) => pushLevel(shown, level.level));
    }
  }, [level]);
  return (
    <div
      className="level-bars"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round((history.at(-1) ?? 0) * 100)}
    >
      {history.map((value, index) => (
        // 声の強弱が見えるよう、大きい音ほど高さの差を広げる
        <span key={index} style={{ transform: `scaleY(${Math.max(0.1, value ** 2)})` }} />
      ))}
    </div>
  );
}
