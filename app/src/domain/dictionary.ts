/** 辞書の画面に出すものと、入力の整え方（設計書 5.6・8.2）。値を返すだけ */

import type { DictionaryEntryView } from "../generated/DictionaryEntryView";

/** 1つの言葉の長さの上限。Rust 側（MAX_WORD_CHARS）と同じ */
export const MAX_WORD_CHARS = 50;
/** これ以下の長さのかなは、ほかの言葉の途中にも当たりやすい */
const SHORT_KANA = 2;

/** 「、」か改行で並べた言葉を分ける。空のものは除く。英語の中の空白では分けない */
export function splitWords(raw: string): string[] {
  return raw
    .split(/[、,，\r\n]+/)
    .map((word) => word.trim())
    .filter((word) => word !== "");
}

export function joinWords(words: readonly string[]): string {
  return words.join("、");
}

/** 誤って別の所に当たりやすい、短いかなの言葉 */
export function riskyWords(words: readonly string[]): string[] {
  return words.filter((word) => [...word].length <= SHORT_KANA && /^[ぁ-ゖァ-ヺー]+$/.test(word));
}

/** 聞き取りに使われない時だけ、その理由。置き換えには使われる */
export function whyNotHeard(
  entry: Pick<DictionaryEntryView, "forListening" | "listening">
): string | null {
  if (!entry.forListening) {
    return "置き換えだけに使います";
  }
  switch (entry.listening) {
    case "tooShort":
      return "聞き取りには使われません（3文字以上の表記か読みが要ります）";
    case "unknownLetters":
      return "聞き取りには使われません（モデルが書けない文字があります。読みを足してください）";
    default:
      return null;
  }
}

/** ひらがなをカタカナにし、英字の大小をそろえる。探す時だけに使う */
function searchKey(text: string): string {
  return text
    .replace(/[ぁ-ゖ]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 0x60))
    .toLowerCase();
}

/** 表記・読み・誤りの例・授業のどれかに、探す文字を含む言葉。空なら全部 */
export function searchEntries(
  entries: readonly DictionaryEntryView[],
  query: string
): DictionaryEntryView[] {
  const wanted = searchKey(query.trim());
  return entries.filter((entry) =>
    [entry.surface, ...entry.readings, ...entry.variants, entry.courseName ?? "全体"].some((text) =>
      searchKey(text).includes(wanted)
    )
  );
}
