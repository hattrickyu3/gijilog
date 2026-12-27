import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { Pause, Play, SkipBack, Volume2, VolumeX } from "lucide-react";

import { formatClock, toAppError } from "../../domain/minutesDisplay";
import { lineIdAt, loudnessOf, MAX_VOLUME, PLAY_SPEEDS, REWIND_SECONDS } from "../../domain/minutesRows";
import type { SegmentView } from "../../generated/SegmentView";
import { minutes } from "../../infra/tauriBridge";

export interface PlayerHandle {
  /** その時刻から再生する */
  readonly playFrom: (ms: number) => void;
}

/** 前に選んだ再生の音量（%）。アプリを閉じるまで、別の議事録を開いても使う */
let chosenVolume = MAX_VOLUME;

/**
 * 保存した音声の再生（設計書 8.3）。
 *
 * 約束：
 *   - 行の時刻と音声.wav の位置は同じ0から数えるので、ずらさずにそのまま使う
 *   - 音量は、この再生の部品だけに効く。録音・音声.wav・PC 全体の音量には触れない
 */
export function PlayerBar({
  sessionId,
  segments,
  durationMs,
  onLine,
  onBroken,
  ref,
}: {
  readonly sessionId: string;
  readonly segments: readonly SegmentView[];
  readonly durationMs: number;
  /** 今聞いている行が変わった。行と行の間なら null */
  readonly onLine: (lineId: string | null) => void;
  /** 音声を開けなかった */
  readonly onBroken: () => void;
  readonly ref: Ref<PlayerHandle>;
}) {
  const audio = useRef<HTMLAudioElement>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [isPlaying, setIsPlaying] = useState(false);
  const [positionMs, setPositionMs] = useState(0);
  const [speed, setSpeed] = useState(1);
  const [volume, setVolume] = useState(chosenVolume);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let isCurrent = true;
    minutes.audioUrl(sessionId).then(
      (found) => isCurrent && (found ? setUrl(found) : onBroken()),
      (reason) => isCurrent && setError(toAppError(reason).message)
    );
    return () => {
      isCurrent = false;
      onLine(null);
    };
  }, [sessionId]);

  function play() {
    audio.current?.play().catch((reason) => {
      // 再生が始まる前に、続けて別の場所へ移った時は失敗ではない
      if (!(reason instanceof DOMException && reason.name === "AbortError")) {
        setError(toAppError(reason).message);
      }
    });
  }

  function seek(ms: number) {
    if (audio.current) {
      audio.current.currentTime = Math.max(0, ms) / 1000;
    }
  }

  function notice() {
    const ms = Math.round((audio.current?.currentTime ?? 0) * 1000);
    setPositionMs(ms);
    onLine(lineIdAt(segments, ms));
  }

  useImperativeHandle(ref, () => ({
    playFrom: (ms) => {
      seek(ms);
      play();
    },
  }));

  return (
    <div className="player" role="group" aria-label="音声の再生">
      {url && (
        <audio
          ref={audio}
          src={url}
          preload="metadata"
          onPlay={() => setIsPlaying(true)}
          onPause={() => setIsPlaying(false)}
          onTimeUpdate={notice}
          onSeeked={notice}
          onLoadedMetadata={(e) => {
            e.currentTarget.playbackRate = speed;
            e.currentTarget.volume = loudnessOf(volume);
          }}
          onError={onBroken}
        />
      )}
      <button
        type="button"
        className="btn btn-square"
        aria-label={`${REWIND_SECONDS}秒戻る`}
        title={`${REWIND_SECONDS}秒戻る`}
        disabled={!url}
        onClick={() => seek(positionMs - REWIND_SECONDS * 1000)}
      >
        <SkipBack size={18} strokeWidth={1.8} aria-hidden />
      </button>
      <button
        type="button"
        className="btn btn-square"
        aria-label={isPlaying ? "一時停止" : "再生"}
        title={isPlaying ? "一時停止" : "再生"}
        disabled={!url}
        onClick={() => (isPlaying ? audio.current?.pause() : play())}
      >
        {isPlaying ? (
          <Pause size={18} strokeWidth={1.8} aria-hidden />
        ) : (
          <Play size={18} strokeWidth={1.8} aria-hidden />
        )}
      </button>
      <input
        type="range"
        className="player-position"
        aria-label="再生の位置"
        aria-valuetext={formatClock(positionMs)}
        min={0}
        max={durationMs}
        step={1000}
        value={Math.min(positionMs, durationMs)}
        disabled={!url}
        onChange={(e) => seek(Number(e.target.value))}
      />
      <span className="player-time">
        {formatClock(positionMs)} / {formatClock(durationMs)}
      </span>
      <label className="player-speed">
        <span className="visually-hidden">再生の速さ</span>
        <select
          value={speed}
          onChange={(e) => {
            const next = Number(e.target.value);
            setSpeed(next);
            if (audio.current) {
              audio.current.playbackRate = next;
            }
          }}
        >
          {PLAY_SPEEDS.map((one) => (
            <option key={one} value={one}>
              {one}倍
            </option>
          ))}
        </select>
      </label>
      <label className="player-volume" title="再生の音量">
        {volume === 0 ? (
          <VolumeX size={18} strokeWidth={1.8} aria-hidden />
        ) : (
          <Volume2 size={18} strokeWidth={1.8} aria-hidden />
        )}
        <span className="visually-hidden">再生の音量</span>
        <input
          type="range"
          aria-valuetext={`${volume}%`}
          min={0}
          max={MAX_VOLUME}
          step={5}
          value={volume}
          disabled={!url}
          onChange={(e) => {
            const next = Number(e.target.value);
            chosenVolume = next;
            setVolume(next);
            if (audio.current) {
              audio.current.volume = loudnessOf(next);
            }
          }}
        />
      </label>
      {error && (
        <span className="text-error" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

/** 音声が無い時に、再生の帯の代わりに出す */
export function NoAudio({ onSearch }: { readonly onSearch: () => void }) {
  return (
    <div className="player">
      <VolumeX size={18} strokeWidth={1.8} aria-hidden />
      <span className="player-missing">
        音声.wav が見つからないか、長さが変わっているため、再生できません。文字の編集と書き出しは続けられます。
      </span>
      <button type="button" className="btn btn-small" onClick={onSearch}>
        探し直す
      </button>
    </div>
  );
}
