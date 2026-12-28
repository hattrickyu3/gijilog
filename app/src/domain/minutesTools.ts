import type { HighlightTool } from "./notes";

/** 録音・詳細の画面でできる操作 */
export type MinutesTool =
  | "stop"
  | "onlyHighlights"
  | "copy"
  | "section"
  | "pause"
  | "rename"
  | "summary"
  | "correction"
  | "candidates"
  | "reapply"
  | "relisten"
  | "separate"
  | "highlights"
  | "export"
  | "folder"
  | "share"
  | "saveCopy"
  | "delete";

export interface ToolPlaces {
  /** いつも見える所に出すもの */
  readonly front: readonly MinutesTool[];
  /** 「そのほかの操作」を押すと出るもの。まとまりごとに線で分ける */
  readonly menu: readonly (readonly MinutesTool[])[];
}

/** 表に出すもの。録音中は止めること、録り終えた後は読むことだけに絞る */
const FRONT: readonly MinutesTool[] = ["stop", "onlyHighlights", "copy"];

/** メニューの並び */
const MENU: readonly (readonly MinutesTool[])[] = [
  ["section", "pause"],
  ["rename", "summary", "correction", "candidates"],
  ["reapply", "relisten", "separate", "highlights"],
  ["share", "saveCopy", "export", "folder"],
  ["delete"],
];

/**
 * 今できる操作を、表とメニューに分ける。
 *
 * 約束：
 *   - 今できる操作は、表かメニューのどちらか1か所に、必ず出る
 *   - 見るだけの議事録には、中身を変えない操作しか出さない
 *   - メニューに、空のまとまりは無い
 *   - スマホでは、フォルダと AI の操作の代わりに、共有と端末への保存を出す
 */
export function placeTools(session: {
  readonly readOnly: boolean;
  readonly isLive: boolean;
  readonly isRecording: boolean;
  readonly isReady: boolean;
  readonly hasText: boolean;
  /** 音声から聞き直せる行があるか */
  readonly canRelisten: boolean;
  readonly speakerTool: "none" | "separate" | "working";
  readonly highlighting: HighlightTool;
  readonly isPhone?: boolean;
}): ToolPlaces {
  const { isLive, isReady, readOnly, isPhone = false } = session;
  const canChange = !readOnly;
  const usable: Record<MinutesTool, boolean> = {
    stop: canChange && isLive,
    onlyHighlights: isReady,
    copy: isReady,
    section: canChange && isLive,
    pause: canChange && session.isRecording,
    rename: canChange,
    summary: canChange && isReady && session.hasText && !isPhone,
    correction: canChange,
    candidates: canChange,
    reapply: canChange && !isLive,
    relisten: canChange && session.canRelisten,
    separate: canChange && session.speakerTool === "separate",
    highlights: canChange && (session.highlighting === "pick" || session.highlighting === "again"),
    export: canChange && isReady && !isPhone,
    folder: isReady && !isPhone,
    share: isReady && isPhone,
    saveCopy: isReady && isPhone,
    delete: canChange && isReady,
  };
  return {
    front: FRONT.filter((tool) => usable[tool]),
    menu: MENU.map((group) => group.filter((tool) => usable[tool])).filter(
      (group) => group.length > 0
    ),
  };
}
