import { describe, expect, it } from "vitest";
import {
  AudioFilePath,
  ModelFilePath,
  ThreadCount,
  calculateRtfx,
  formatRtfx,
} from "./transcription";

describe("ThreadCount の約束", () => {
  it("境界値 1 と 64 を受け入れる", () => {
    expect(new ThreadCount(1).value).toBe(1);
    expect(new ThreadCount(64).value).toBe(64);
    expect(new ThreadCount(8).value).toBe(8);
  });

  it("0・65・小数・NaN はエラーにする", () => {
    expect(() => new ThreadCount(0)).toThrow("1〜64");
    expect(() => new ThreadCount(-1)).toThrow("1〜64");
    expect(() => new ThreadCount(65)).toThrow("1〜64");
    expect(() => new ThreadCount(4.5)).toThrow("1〜64");
    expect(() => new ThreadCount(Number.NaN)).toThrow("1〜64");
  });
});

describe("AudioFilePath の約束", () => {
  it("前後の空白を除いた .wav パスを受け入れる（大文字拡張子も可）", () => {
    expect(new AudioFilePath("  samples/test.wav  ").value).toBe(
      "samples/test.wav"
    );
    expect(new AudioFilePath("C:\\audio\\VOICE.WAV").value).toBe(
      "C:\\audio\\VOICE.WAV"
    );
  });

  it("空文字や .wav 以外はエラーにする", () => {
    expect(() => new AudioFilePath("")).toThrow("音声ファイル");
    expect(() => new AudioFilePath("   ")).toThrow("音声ファイル");
    expect(() => new AudioFilePath("samples/test.mp3")).toThrow(".wav");
    expect(() => new AudioFilePath(".wav")).toThrow("音声ファイル");
  });
});

describe("ModelFilePath の約束", () => {
  it(".safetensors パスを受け入れる", () => {
    expect(
      new ModelFilePath("models/haas-ja-ternary.safetensors").value
    ).toBe("models/haas-ja-ternary.safetensors");
  });

  it("空文字や .safetensors 以外はエラーにする", () => {
    expect(() => new ModelFilePath("")).toThrow("モデルファイル");
    expect(() => new ModelFilePath("models/model.bin")).toThrow(
      ".safetensors"
    );
  });
});

describe("calculateRtfx / formatRtfx の約束", () => {
  it("音声長と処理時間から実時間倍率を計算・整形する", () => {
    expect(calculateRtfx(10.0, 1000)).toBeCloseTo(10.0, 5);
    expect(formatRtfx(10.44, 1069.4)).toBe("9.8x");
    expect(formatRtfx(0, 500)).toBe("0.0x");
  });

  it("負の音声長や 0 以下の処理時間はエラーにする", () => {
    expect(() => calculateRtfx(-1, 1000)).toThrow("0以上");
    expect(() => calculateRtfx(5, 0)).toThrow("0より大きい");
    expect(() => calculateRtfx(5, -10)).toThrow("0より大きい");
    expect(() => calculateRtfx(Number.POSITIVE_INFINITY, 100)).toThrow();
  });
});
