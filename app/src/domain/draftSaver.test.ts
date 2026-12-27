import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DraftSaver, QUIET_MS, type SaveStatus } from "./draftSaver";

/** 送られたものを順に覚え、返事を好きな時に返せる保存先 */
function fakeStore() {
  const sent: string[] = [];
  const answers: { resolve: () => void; reject: (reason: unknown) => void }[] = [];
  const reply = (what: string) => {
    sent.push(what);
    return new Promise<void>((resolve, reject) => answers.push({ resolve, reject }));
  };
  return {
    sent,
    store: { edit: (text: string) => reply(text), revert: () => reply("〈認識に戻す〉") },
    ok: async () => {
      answers.shift()!.resolve();
      await vi.advanceTimersByTimeAsync(0);
    },
    fail: async () => {
      answers.shift()!.reject({ code: "STORE_WRITE_FAILED", message: "空きがない", retryable: true });
      await vi.advanceTimersByTimeAsync(0);
    },
  };
}

function open(openedText = "前", wasLocked = false) {
  const fake = fakeStore();
  const statuses: SaveStatus[] = [];
  const saver = new DraftSaver({ openedText, wasLocked }, fake.store, (s) => statuses.push(s));
  return { ...fake, saver, statuses };
}

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

describe("8.4 編集の決まり", () => {
  it("0.8秒打たなければ1回だけ送る。打ち続ける間は送らない", async () => {
    const { saver, sent } = open();
    saver.type("前あ");
    await vi.advanceTimersByTimeAsync(QUIET_MS - 1);
    saver.type("前あい");
    await vi.advanceTimersByTimeAsync(QUIET_MS - 1);
    expect(sent).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(sent).toEqual(["前あい"]);
  });

  it("変換中は送らず、確定してから送る", async () => {
    const { saver, sent } = open();
    saver.setComposing(true);
    saver.type("前か");
    await vi.advanceTimersByTimeAsync(QUIET_MS * 10);
    expect(sent).toEqual([]);
    saver.type("前化");
    saver.setComposing(false);
    await vi.advanceTimersByTimeAsync(QUIET_MS);
    expect(sent).toEqual(["前化"]);
  });

  it("変えずに閉じたら、また元の文字に打ち直しただけでも、何も送らない", async () => {
    const { saver, sent } = open();
    expect(await saver.flush()).toBe(true);
    saver.type("前あ");
    saver.type("前");
    await vi.advanceTimersByTimeAsync(QUIET_MS);
    expect(await saver.flush()).toBe(true);
    expect(sent).toEqual([]);
  });

  it("前の返事を待ってから次を送る。最後に送るのは、いつも一番新しい文字", async () => {
    const { saver, sent, ok } = open();
    saver.type("一");
    const closing = saver.flush();
    saver.type("二");
    await vi.advanceTimersByTimeAsync(QUIET_MS);
    expect(sent).toEqual(["一"]);
    await ok();
    expect(sent).toEqual(["一", "二"]);
    await ok();
    expect(await closing).toBe(true);
    expect(sent).toEqual(["一", "二"]);
  });

  it("失敗したら偽を返して文字を持ち続け、もう一度押すと送り直す", async () => {
    const { saver, sent, statuses, ok, fail } = open();
    saver.type("直した");
    const first = saver.flush();
    await fail();
    expect(await first).toBe(false);
    expect(statuses.at(-1)).toMatchObject({ type: "failed", error: { message: "空きがない" } });
    const second = saver.flush();
    await ok();
    expect(await second).toBe(true);
    expect(sent).toEqual(["直した", "直した"]);
    expect(statuses.at(-1)).toEqual({ type: "idle" });
  });
});

describe("Esc で編集前に戻す", () => {
  it("まだ保存していなければ、何も送らない", async () => {
    const { saver, sent } = open();
    saver.type("前あ");
    expect(await saver.cancel()).toBe(true);
    await vi.advanceTimersByTimeAsync(QUIET_MS * 2);
    expect(sent).toEqual([]);
  });

  it.each([
    ["もともと機械の行なら、認識結果に戻す", false, "〈認識に戻す〉"],
    ["もともと人の行なら、前の文字で上書きする", true, "前"],
  ])("保存した後で、%s", async (_, wasLocked, wanted) => {
    const { saver, sent, ok } = open("前", wasLocked);
    saver.type("途中");
    const saving = saver.flush();
    const cancelling = saver.cancel();
    expect(sent).toEqual(["途中"]);
    await ok();
    expect(sent).toEqual(["途中", wanted]);
    await ok();
    expect(await cancelling).toBe(true);
    await saving;
    await vi.advanceTimersByTimeAsync(QUIET_MS * 2);
    expect(sent).toHaveLength(2);
  });
});
