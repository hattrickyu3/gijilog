/** 録音の日時の見せ方と、週ごとのまとめ方。録った場所の時刻のまま扱う。値を返すだけ */

const WEEKDAYS = "日月火水木金土";
const DAY_MS = 86_400_000;

interface Moment {
  readonly year: number;
  readonly month: number;
  readonly day: number;
  readonly weekday: string;
  /** 10:40 の形。時の頭に0を付けない */
  readonly time: string;
  /** 日の通し番号 */
  readonly dayNumber: number;
}

/** 読めない時刻なら null。時差は換算しない */
export function momentOf(rfc3339: string): Moment | null {
  const found = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(rfc3339);
  if (!found) {
    return null;
  }
  const [year, month, day, hour] = found.slice(1, 5).map(Number);
  const dayNumber = Date.UTC(year, month - 1, day) / DAY_MS;
  return {
    year,
    month,
    day,
    weekday: WEEKDAYS[new Date(dayNumber * DAY_MS).getUTCDay()],
    time: `${hour}:${found[5]}`,
    dayNumber,
  };
}

/** 12月23日（水）10:40から */
export function startedAt(rfc3339: string): string {
  const at = momentOf(rfc3339);
  return at ? `${at.month}月${at.day}日（${at.weekday}）${at.time}から` : rfc3339;
}

/** 月曜から始まる週の番号。1970-01-01 は木曜なので、3日ずらす */
const weekOf = (dayNumber: number) => Math.floor((dayNumber + 3) / 7);

/** まとまりの見出し。今週・先週より前は、月ごと */
function groupName(at: Moment | null, today: Moment): string {
  if (!at) {
    return "日時の分からない録音";
  }
  const weeksAgo = weekOf(today.dayNumber) - weekOf(at.dayNumber);
  if (weeksAgo <= 0) {
    return "今週";
  }
  if (weeksAgo === 1) {
    return "先週";
  }
  return at.year === today.year ? `${at.month}月` : `${at.year}年${at.month}月`;
}

export interface Group<T> {
  readonly name: string;
  readonly items: readonly T[];
}

/**
 * 週と月でまとめる。
 *
 * 約束：渡した物は、渡した順のまま、ちょうど1回ずつ出る。空のまとまりは無い
 */
export function groupByWeek<T extends { readonly createdAt: string }>(
  list: readonly T[],
  now: string
): Group<T>[] {
  const today = momentOf(now);
  const groups: { name: string; items: T[] }[] = [];
  for (const one of list) {
    const name = today ? groupName(momentOf(one.createdAt), today) : "録音";
    const last = groups.at(-1);
    if (last?.name === name) {
      last.items.push(one);
    } else {
      groups.push({ name, items: [one] });
    }
  }
  return groups;
}

/** 今の時刻を、この PC の時計で 2026-12-24T10:30 の形にする */
export function localNow(now: Date): string {
  const two = (value: number) => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}T${two(now.getHours())}:${two(now.getMinutes())}`;
}
