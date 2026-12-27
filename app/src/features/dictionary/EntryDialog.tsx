import { useEffect, useState } from "react";
import { Check, TriangleAlert } from "lucide-react";

import { joinWords, MAX_WORD_CHARS, riskyWords, splitWords } from "../../domain/dictionary";
import { toAppError } from "../../domain/minutesDisplay";
import type { DictionaryEntryView } from "../../generated/DictionaryEntryView";
import { minutes } from "../../infra/tauriBridge";
import { CourseField } from "../library/fields";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";

/** 言葉を足す・直す窓 */
export function EntryDialog({
  entry,
  onSaved,
  onClose,
}: {
  /** 直す言葉。null なら新しく足す */
  readonly entry: DictionaryEntryView | null;
  readonly onSaved: (entry: DictionaryEntryView) => void;
  readonly onClose: () => void;
}) {
  const [surface, setSurface] = useState(entry?.surface ?? "");
  const [readings, setReadings] = useState(joinWords(entry?.readings ?? []));
  const [variants, setVariants] = useState(joinWords(entry?.variants ?? []));
  const [courseName, setCourseName] = useState(entry?.courseName ?? "");
  const [forListening, setForListening] = useState(entry?.forListening ?? true);
  const [courses, setCourses] = useState<readonly string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  useEffect(() => void minutes.listCourses().then(setCourses, () => undefined), []);
  const risky = riskyWords([...splitWords(readings), ...splitWords(variants)]);

  async function save(event: React.FormEvent) {
    event.preventDefault();
    setIsBusy(true);
    setError(null);
    try {
      onSaved(
        await minutes.saveEntry({
          id: entry?.id ?? null,
          surface,
          readings: splitWords(readings),
          variants: splitWords(variants),
          courseName: courseName.trim() || null,
          enabled: entry?.enabled ?? true,
          forListening,
        })
      );
      onClose();
    } catch (reason) {
      setError(toAppError(reason).message);
      setIsBusy(false);
    }
  }

  return (
    <Dialog title={entry ? "言葉を直す" : "言葉を追加"} onClose={onClose}>
      <form className="dialog-form" onSubmit={(event) => void save(event)}>
        <label className="field">
          <span className="field-label">正しい表記（例：Haas）</span>
          <input
            type="text"
            value={surface}
            maxLength={MAX_WORD_CHARS}
            autoFocus
            required
            onChange={(e) => setSurface(e.target.value)}
          />
        </label>
        <WordsField
          label="読み（かな。例：ハース）"
          value={readings}
          onChange={setReadings}
        />
        <WordsField
          label="聞き取りがよく間違える書き方（例：ハウス）"
          value={variants}
          onChange={setVariants}
        />
        <p className="help">
          読みか間違える書き方の、どちらかを入れてください。いくつもある時は「、」で区切ります。
        </p>
        {risky.length > 0 && (
          <div className="notice notice-warning" role="status">
            <TriangleAlert size={18} strokeWidth={2} aria-hidden />
            <span>
              {risky.map((word) => `「${word}」`).join("")}
              は短いので、関係のない言葉の途中まで直してしまうことがあります。
            </span>
          </div>
        )}
        <CourseField
          label="使う授業（空なら、すべての議事録で使う）"
          value={courseName}
          courses={courses}
          onChange={setCourseName}
        />
        <label className="word-switch">
          <input
            type="checkbox"
            checked={forListening}
            onChange={(e) => setForListening(e.target.checked)}
          />
          聞き取りにも使う
        </label>
        <p className="help">
          設定の「辞書の言葉で聞き取る」がオンの時に効きます。似た別の言葉までこの言葉になってしまう時は、外してください。
        </p>
        {error && <InlineError message={error} />}
        <div className="dialog-actions">
          <button type="button" className="btn" onClick={onClose}>
            やめる
          </button>
          <button type="submit" className="btn btn-main" disabled={isBusy}>
            <Check size={18} strokeWidth={1.8} aria-hidden />
            <span>{entry ? "変更する" : "追加する"}</span>
          </button>
        </div>
      </form>
    </Dialog>
  );
}

function WordsField({
  label,
  value,
  onChange,
}: {
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
}) {
  return (
    <label className="field">
      <span className="field-label">{label}</span>
      <input type="text" value={value} onChange={(e) => onChange(e.target.value)} />
    </label>
  );
}
