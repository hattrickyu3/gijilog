import { describe, expect, it } from "vitest";

import { groupByWeek, localNow, momentOf, startedAt } from "./calendar";

const at = (day: string) => ({ createdAt: `${day}T09:05:00+09:00` });

describe("録音の日時", () => {
  it("録った場所の時刻のまま、曜日を付けて出す。読めなければ、そのまま出す", () => {
    expect(startedAt("2026-12-23T10:40:00+09:00")).toBe("12月23日（水）10:40から");
    expect(startedAt("2027-01-01T00:05:00-08:00")).toBe("1月1日（金）0:05から");
    expect(startedAt("いつか")).toBe("いつか");
    expect(momentOf("2028-02-29T23:59:00+09:00")).toMatchObject({ day: 29, weekday: "火" });
  });

  it("月曜から始まる週で、今週・先週・月に分け、順番も数も変えない", () => {
    const list = ["2026-12-27", "2026-12-21", "2026-12-20", "2026-12-14", "2026-12-13", "2026-11-30", "2025-12-31"].map(at);
    const groups = groupByWeek(list, "2026-12-27T23:59");
    expect(groups.map((g) => [g.name, g.items.length])).toEqual([
      ["今週", 2],
      ["先週", 2],
      ["12月", 1],
      ["11月", 1],
      ["2025年12月", 1],
    ]);
    expect(groups.flatMap((g) => g.items)).toEqual(list);
    expect(groupByWeek([], "2026-12-27T00:00")).toEqual([]);
  });

  it("月曜になると、前の日は先週になる。時計が戻っていても、先の日付は今週に入れる", () => {
    expect(groupByWeek([at("2026-12-27")], "2026-12-28T00:00")[0].name).toBe("先週");
    expect(groupByWeek([at("2027-01-09")], "2026-12-28T00:00")[0].name).toBe("今週");
  });

  it("今の時刻は、この PC の時計で読む", () => {
    expect(localNow(new Date(2026, 0, 5, 7, 3))).toBe("2026-01-05T07:03");
  });
});
