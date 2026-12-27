import { useState, useSyncExternalStore } from "react";

/**
 * 今読んでいる所の時刻（ミリ秒）。
 *
 * 本文を送るたびに変わるので、画面の全体を描き直さず、見ている部品（時間の柱とメモ）だけに伝える
 */
export interface SeenPlace {
  readonly get: () => number;
  readonly tell: (ms: number) => void;
  readonly watch: (onChange: () => void) => () => void;
}

export function useSeenPlace(): SeenPlace {
  const [place] = useState<SeenPlace>(() => {
    let seen = 0;
    const watchers = new Set<() => void>();
    return {
      get: () => seen,
      tell: (ms) => {
        if (ms !== seen) {
          seen = ms;
          watchers.forEach((onChange) => onChange());
        }
      },
      watch: (onChange) => {
        watchers.add(onChange);
        return () => watchers.delete(onChange);
      },
    };
  });
  return place;
}

export const useSeenMs = (place: SeenPlace) => useSyncExternalStore(place.watch, place.get);
