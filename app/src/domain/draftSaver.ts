/**
 * 編集中の1行を、打つ手が止まったら保存する係（設計書 8.4）。
 * 保存そのものは渡された関数に任せ、ここでは「いつ・何を・どの順で送るか」だけを決める。
 */

import type { AppError } from "../generated/AppError";
import { toAppError } from "./minutesDisplay";

/** 打つ手が止まってから保存するまでの間（ミリ秒） */
export const QUIET_MS = 800;

export interface LineToEdit {
  /** 編集を始めた時に出ていた文字 */
  readonly openedText: string;
  /** 編集を始めた時に、もう人の行だったか */
  readonly wasLocked: boolean;
}

export interface LineStore {
  readonly edit: (text: string) => Promise<unknown>;
  /** 認識結果に戻す */
  readonly revert: () => Promise<unknown>;
}

export type SaveStatus =
  | { readonly type: "idle" }
  | { readonly type: "saving" }
  | { readonly type: "failed"; readonly error: AppError };

/**
 * 約束：
 *   - 送るのは1つずつ。前の返事が来るまで次を送らないので、古い文字が新しい文字を上書きしない
 *   - 日本語の変換中は送らない
 *   - 変えていなければ、何も送らない（ロックもされない）
 *   - 失敗しても文字は持ち続け、次の保存でもう一度送る
 */
export class DraftSaver {
  private text: string;
  /** 最後に保存できた文字 */
  private saved: string;
  private isComposing = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private sending: Promise<boolean> | null = null;

  constructor(
    private readonly line: LineToEdit,
    private readonly store: LineStore,
    private readonly onStatus: (status: SaveStatus) => void
  ) {
    this.text = line.openedText;
    this.saved = line.openedText;
  }

  type(text: string): void {
    this.text = text;
    this.schedule();
  }

  setComposing(isComposing: boolean): void {
    this.isComposing = isComposing;
    this.schedule();
  }

  /** 残りを今すぐ保存する。最後まで保存できたら真 */
  async flush(): Promise<boolean> {
    this.cancelTimer();
    while (this.sending) {
      await this.sending;
    }
    if (this.text === this.saved) {
      return true;
    }
    const text = this.text;
    const isSaved = await this.send(async () => {
      await this.store.edit(text);
      this.saved = text;
    });
    // 待っている間に続きを打っていたら、それも送る
    return isSaved && (this.text === text || this.flush());
  }

  /** 編集を始める前に戻す。戻せたら真 */
  async cancel(): Promise<boolean> {
    this.cancelTimer();
    while (this.sending) {
      await this.sending;
    }
    this.text = this.line.openedText;
    if (this.saved === this.line.openedText) {
      this.onStatus({ type: "idle" });
      return true;
    }
    return this.send(async () => {
      if (this.line.wasLocked) {
        await this.store.edit(this.line.openedText);
      } else {
        await this.store.revert();
      }
      this.saved = this.line.openedText;
    });
  }

  private schedule(): void {
    this.cancelTimer();
    if (!this.isComposing && this.text !== this.saved) {
      this.timer = setTimeout(() => void this.flush(), QUIET_MS);
    }
  }

  private cancelTimer(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }

  private async send(action: () => Promise<void>): Promise<boolean> {
    this.onStatus({ type: "saving" });
    this.sending = action().then(
      () => {
        this.onStatus({ type: "idle" });
        return true;
      },
      (reason) => {
        this.onStatus({ type: "failed", error: toAppError(reason) });
        return false;
      }
    );
    try {
      return await this.sending;
    } finally {
      this.sending = null;
    }
  }
}
