/**
 * 通信と、音声・文字の行き先の説明。値を返すだけ。
 *
 * 約束：
 *   - アプリ全体の説明は、`PRIVACY.md` の1つだけ。公開の置き場と、設定の「このアプリについて」で同じ物を使う
 *   - 実際の通信と同じにする。通信の仕方を変えたら、`PRIVACY.md` も変える
 *     （試験：T-53・T-54 AI が読む時、T-01・T-39 音声を扱う部品は通信できない）
 *   - アプリ全体の「何も送らない」を、画面のほかの所に書かない（outgoing.test.ts が見張る）
 */

/** モデルの取得ボタンに添える文。取得のことだけを言う */
export const DOWNLOAD_NOTE =
  "この取得では、モデルを受け取るだけです。音声や文字は送りません。";

export type Privacy = {
  readonly title: string;
  readonly paragraphs: readonly string[];
};

/** `PRIVACY.md` を、画面に出す形にする。約束：「# 題名」と段落だけの文を受け取り、字は変えない */
export function readPrivacy(source: string): Privacy {
  const [title = "", ...paragraphs] = source.replaceAll("\r\n", "\n").trim().split(/\n{2,}/);
  if (!title.startsWith("# ") || paragraphs.length === 0) {
    throw new Error("プライバシーの説明は「# 題名」で始め、段落を1つ以上書いてください");
  }
  return { title: title.slice(2), paragraphs };
}
