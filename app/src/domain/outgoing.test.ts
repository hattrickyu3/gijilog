import { describe, expect, it } from "vitest";

import privacy from "../../../PRIVACY.md?raw";
import { DOWNLOAD_NOTE, readPrivacy } from "./outgoing";

const screens = import.meta.glob<string>(
  ["../App.tsx", "../features/**/*.{ts,tsx}", "./*.ts", "!./*.test.ts", "!./outgoing.ts"],
  { query: "?raw", import: "default", eager: true }
);

describe("音声と文字の行き先の説明", () => {
  const { title, paragraphs } = readPrivacy(privacy);
  const all = paragraphs.join("\n");

  it("初めに「基本的に外に出ないが、外部のものを使った時は別」と言う", () => {
    expect(title).toBe("プライバシーについて");
    expect(paragraphs[0]).toBe(
      "基本的に、音声や文字は外に出ません。ただし、MCP など外部のものを利用した際には、その限りではありません。"
    );
  });

  it("実際にある通信（つないだ AI・モデルの取得・画面の部品）を全部書き、「通信は無い」と言い切らない", () => {
    for (const word of ["AI とつなぐ", "初めはオフ", "Hugging Face", "WebView2"]) {
      expect(all).toContain(word);
    }
    expect(all).not.toMatch(/一切|通信しません|通信はありません|どの場合も/);
  });

  it("画面に出すのは、文書の文そのまま。書き方の印は残らない", () => {
    expect(privacy.replaceAll("\r\n", "\n")).toBe(`# ${title}\n\n${paragraphs.join("\n\n")}\n`);
    expect(all).not.toMatch(/[*`#[\]|]/);
    expect(readPrivacy(privacy.replace(/\r?\n/g, "\r\n"))).toEqual({ title, paragraphs });
    for (const bad of ["", "題名\n\n文", "# 題名"]) {
      expect(() => readPrivacy(bad)).toThrow();
    }
  });

  it("取得の文は、アプリ全体のことを言い切らない", () => {
    expect(DOWNLOAD_NOTE).toContain("この取得では");
  });

  it("「外に出ない」「送らない」という言い切りが、ほかの画面に無い（T-66）", () => {
    expect(Object.keys(screens).length).toBeGreaterThan(50);
    const claim =
      /通信するのは|通信しません|(PC|パソコン|端末)\s*(の外)?(から|へ|に)[^。]{0,6}(出ません|出ない|出しません)|外(に|へ|部に|部へ)[^。]{0,6}(出ません|出しません|送りません|送らない)|音声も文字も(この|送|外)|(文字|何も|どこへも|どこにも)[^。]{0,8}送りません/;
    // 注釈は画面に出ない
    const shown = (source: string) => source.replace(/\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gm, "");
    const wrong = Object.entries(screens).filter(([, source]) => claim.test(shown(source)));
    expect(wrong.map(([path]) => path)).toEqual([]);
    // 見張りそのものが働いていること
    for (const text of ["文字は PC から出ません", "音声は外に出しません", "どこへも送りません"]) {
      expect(claim.test(text)).toBe(true);
    }
  });
});
