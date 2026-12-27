import { describe, expect, it } from "vitest";

import { sectionMethodNote, SECTION_METHODS } from "./sectionMethods";

describe("区切りの候補の選び方", () => {
  it("2つの方式が1回ずつ出て、初めの方式が先に並ぶ", () => {
    expect(SECTION_METHODS.map((one) => one.method)).toEqual(["topic", "pauses"]);
  });

  it("モデルが無いのに「話の中身」なら、今の動き方と直し方を言う", () => {
    for (const state of ["absent", "downloading", "invalid"] as const) {
      expect(sectionMethodNote("topic", state)).toContain("今は「間と言い回し」で探します");
      expect(sectionMethodNote("topic", state)).toContain("「重要の印」の欄で取得すると");
    }
  });

  it("それ以外では、認めるまで見出しにならないことを言う", () => {
    for (const note of [
      sectionMethodNote("topic", "ready"),
      sectionMethodNote("pauses", "ready"),
      sectionMethodNote("pauses", "absent"),
    ]) {
      expect(note).toContain("「区切る」を押した所だけ");
      expect(note).toContain("どちらの方式でも");
    }
  });
});
