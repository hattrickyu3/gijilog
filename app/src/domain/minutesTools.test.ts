import { describe, expect, it } from "vitest";

import { placeTools } from "./minutesTools";

const ready = {
  readOnly: false,
  isLive: false,
  isRecording: false,
  isReady: true,
  hasText: true,
  canRelisten: true,
  speakerTool: "separate",
  highlighting: "pick",
} as const;

const live = {
  ...ready,
  isLive: true,
  isRecording: true,
  isReady: false,
  canRelisten: false,
  speakerTool: "none",
  highlighting: "none",
} as const;

const all = (places: ReturnType<typeof placeTools>) =>
  [...places.front, ...places.menu.flat()].sort();

describe("操作の置き場所", () => {
  it("録り終えた議事録では、読むための2つを表に、残りの全部をメニューに出す", () => {
    expect(placeTools(ready)).toEqual({
      front: ["onlyHighlights", "copy"],
      menu: [
        ["rename", "summary", "correction", "candidates"],
        ["reapply", "relisten", "separate", "highlights"],
        ["export", "folder"],
        ["delete"],
      ],
    });
  });

  it("録音中は「停止する」だけを表に出す。録り終えてからの操作は出さない", () => {
    expect(placeTools(live)).toEqual({
      front: ["stop"],
      menu: [["section", "pause"], ["rename", "correction", "candidates"]],
    });
  });

  it("一時停止の間は、一時停止だけが消える", () => {
    const paused = all(placeTools({ ...live, isRecording: false }));
    expect(all(placeTools(live)).filter((tool) => !paused.includes(tool))).toEqual(["pause"]);
  });

  it("使える条件ごとに、その操作だけが出入りし、同じ操作は2か所に出ない", () => {
    const without = (change: Partial<Parameters<typeof placeTools>[0]>) => {
      const shown = all(placeTools({ ...ready, ...change }));
      expect(new Set(shown).size).toBe(shown.length);
      return all(placeTools(ready)).filter((tool) => !shown.includes(tool));
    };
    expect(without({ hasText: false })).toEqual(["summary"]);
    expect(without({ canRelisten: false })).toEqual(["relisten"]);
    expect(without({ speakerTool: "working" })).toEqual(["separate"]);
    expect(without({ speakerTool: "none" })).toEqual(["separate"]);
    expect(without({ highlighting: "working" })).toEqual(["highlights"]);
    expect(without({ highlighting: "none" })).toEqual(["highlights"]);
    expect(without({ highlighting: "again" })).toEqual([]);
  });

  it("スマホでは、フォルダと AI の操作の代わりに、共有と端末への保存を出す", () => {
    const pc = all(placeTools(ready));
    const phone = all(placeTools({ ...ready, isPhone: true }));
    expect(pc.filter((tool) => !phone.includes(tool))).toEqual(["export", "folder", "summary"]);
    expect(phone.filter((tool) => !pc.includes(tool))).toEqual(["saveCopy", "share"]);
    expect(all(placeTools({ ...live, isPhone: true }))).toEqual(all(placeTools(live)));
    expect(all(placeTools({ ...ready, readOnly: true, isPhone: true }))).toEqual([
      "copy",
      "onlyHighlights",
      "saveCopy",
      "share",
    ]);
  });

  it("見るだけの議事録には、中身を変える操作を出さない", () => {
    expect(all(placeTools({ ...ready, readOnly: true }))).toEqual(["copy", "folder", "onlyHighlights"]);
    expect(all(placeTools({ ...live, readOnly: true }))).toEqual([]);
  });
});
