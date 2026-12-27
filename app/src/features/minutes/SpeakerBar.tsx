import { AudioWaveform, UserRound } from "lucide-react";

import { formatLength, type Speaker, type SpeakerFilter } from "../../domain/speakers";

const SIDES = [
  { side: "only", label: "この人だけ" },
  { side: "others", label: "この人以外" },
] as const;

/** 話者の一覧。1人を選ぶと、その人の行と、ほかの人の行を分けて読める */
export function SpeakerBar({
  speakers,
  unknownMs,
  filter,
  isLive,
  onFilter,
}: {
  readonly speakers: readonly Speaker[];
  /** 誰の声か分からない行の長さ */
  readonly unknownMs: number;
  readonly filter: SpeakerFilter | null;
  readonly isLive: boolean;
  readonly onFilter: (filter: SpeakerFilter | null) => void;
}) {
  return (
    <section className="speaker-bar" aria-label="話者で分けて読む">
      <div className="speaker-list">
        {speakers.map(({ label, ms, isAutomatic }) => {
          const isChosen = filter?.label === label;
          return (
            <button
              key={label}
              type="button"
              className="speaker-choice"
              aria-pressed={isChosen}
              title={isChosen ? "全部の行に戻す" : `${label}の行だけを読む`}
              onClick={() =>
                onFilter(isChosen ? null : { label, side: filter?.side ?? "only" })
              }
            >
              {isAutomatic ? (
                <AudioWaveform size={16} strokeWidth={2} aria-hidden />
              ) : (
                <UserRound size={16} strokeWidth={2} aria-hidden />
              )}
              <span className="speaker-label">{label}</span>
              <span className="speaker-length">{formatLength(ms)}</span>
            </button>
          );
        })}
        {unknownMs > 0 && (
          <span className="speaker-unknown">話者不明 {formatLength(unknownMs)}</span>
        )}
      </div>
      {filter && (
        <div className="speaker-sides" role="group" aria-label={`${filter.label}の行の見せ方`}>
          {SIDES.map(({ side, label }) => (
            <button
              key={side}
              type="button"
              className="speaker-side"
              aria-pressed={filter.side === side}
              onClick={() => onFilter({ ...filter, side })}
            >
              {label}
            </button>
          ))}
          <button
            type="button"
            className="btn btn-small"
            onClick={() => onFilter(null)}
          >
            全部の行に戻す
          </button>
          <span className="speaker-note">話者不明の行は、どちらでも残します。</span>
        </div>
      )}
      {!filter && speakers.some((speaker) => speaker.isAutomatic) && (
        <p className="speaker-note">
          番号は、声の似かたで自動で分けたものです。違う人が混ざることも、1人が2つに分かれることもあります。
          {isLive && "録音中は仮の番号で、付け替わることがあります。"}
        </p>
      )}
    </section>
  );
}
