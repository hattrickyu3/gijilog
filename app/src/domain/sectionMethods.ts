/** 区切りの候補の選び方の説明。値を返すだけ */

import type { ModelState } from "../generated/ModelState";
import type { SectionMethod } from "../generated/SectionMethod";

/** 選べる方式。初めの方式が先 */
export const SECTION_METHODS: readonly {
  readonly method: SectionMethod;
  readonly name: string;
  readonly about: string;
}[] = [
  {
    method: "topic",
    name: "話の中身",
    about: "録音を止めた後に文を読み、話題が変わった所を探します。",
  },
  {
    method: "pauses",
    name: "間と言い回し",
    about: "話の間が空いた所と、「次に」「それでは」などで始まる所を探します。",
  },
];

/** 約束：「話の中身」なのにモデルが使えない時は、今どちらで動くかと、何をすれば使えるかを言う */
export function sectionMethodNote(method: SectionMethod, model: ModelState): string {
  if (method === "topic" && model !== "ready") {
    return "文を読むモデルがまだ無いので、今は「間と言い回し」で探します。「重要の印」の欄で取得すると、次の録音から「話の中身」で探します。";
  }
  return "どちらも候補です。議事録の画面で「区切る」を押した所だけが、見出しになります。どちらの方式でも、区切りと候補には、文を読むモデルがあれば代表文が付きます。外れも混ざります。計算はこの PC の中だけで行います。";
}
