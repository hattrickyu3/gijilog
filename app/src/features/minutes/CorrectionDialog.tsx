import { useEffect, useMemo, useState } from "react";
import { ArrowRight, LoaderCircle, Lock, Replace, Undo2 } from "lucide-react";

import {
  changedParts,
  countHits,
  lineGroups,
  MAX_RULE_CHARS,
  type LineGroup,
} from "../../domain/corrections";
import type { LoadedSession } from "../../domain/liveSession";
import { formatClock, isOpenForRecording, toAppError } from "../../domain/minutesDisplay";
import type { CorrectionHit } from "../../generated/CorrectionHit";
import type { CorrectionPreview } from "../../generated/CorrectionPreview";
import type { CorrectionReply } from "../../generated/CorrectionReply";
import type { LineSpan } from "../../generated/LineSpan";
import type { RuleView } from "../../generated/RuleView";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";

/** 打つ手が止まってから件数を調べるまでの間（ミリ秒） */
const QUIET_MS = 250;

export interface Words {
  readonly from: string;
  readonly to: string;
}

/**
 * 一括修正の窓。当てる前に、どこがどう変わるかを見せ、行ごとに外せる。
 *
 * 約束：押すまで議事録は変わらない。件数は、外した行と自分で直した行を除いたもの
 */
export function CorrectionDialog({
  session,
  initial,
  onApplied,
  onOpenLine,
  onClose,
}: {
  readonly session: LoadedSession;
  readonly initial: Words;
  readonly onApplied: (reply: CorrectionReply, words: Words) => void;
  /** 自分で直した行を、開いて直す */
  readonly onOpenLine: (lineId: string) => void;
  readonly onClose: () => void;
}) {
  const { id, state } = session.summary;
  const { rev, segments } = session.minutes;
  const isLive = isOpenForRecording(state);
  const [from, setFrom] = useState(initial.from);
  const [to, setTo] = useState(initial.to);
  const groups = useMemo(() => lineGroups(segments, session.sections), [segments, session.sections]);
  const [span, setSpan] = useState<LineSpan | null>(null);
  const [found, setFound] = useState<CorrectionPreview | null>(null);
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const { firstSegmentId = null, lastSegmentId = null } = span ?? {};

  // 言葉・範囲・議事録のどれかが変わったら、調べ直す
  useEffect(() => {
    setError(null);
    if (from === "") {
      setFound(null);
      return;
    }
    let isCurrent = true;
    const timer = setTimeout(() => {
      minutes.previewCorrection(id, from, to, span).then(
        (next) => isCurrent && setFound(next),
        (reason) => {
          if (isCurrent) {
            setFound(null);
            setError(toAppError(reason).message);
          }
        }
      );
    }, QUIET_MS);
    return () => {
      isCurrent = false;
      clearTimeout(timer);
    };
  }, [id, from, to, firstSegmentId, lastSegmentId, rev]);

  // 言葉を変えたら、前の言葉の件数を見せたままにしない
  function changeWords(change: () => void) {
    setFound(null);
    setExcluded(new Set());
    change();
  }

  function toggle(lineId: string) {
    const next = new Set(excluded);
    if (!next.delete(lineId)) {
      next.add(lineId);
    }
    setExcluded(next);
  }

  async function run(action: () => Promise<void>) {
    setIsBusy(true);
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError(toAppError(reason).message);
    } finally {
      setIsBusy(false);
    }
  }

  const count = countHits(found?.hits ?? [], excluded);
  // 録音中に全体へ当てる時は、今は無くても、これから届く行に効く
  const canWait = isLive && span === null && found !== null && error === null;

  return (
    <Dialog title="一括修正" isWide onClose={onClose}>
      <form
        className="dialog-form"
        onSubmit={(event) => {
          event.preventDefault();
          void run(async () => {
            const reply = await minutes.applyCorrection(id, from, to, span, [...excluded]);
            onApplied(reply, { from, to });
          });
        }}
      >
        <div className="field-row word-pair">
          <label className="field">
            <span className="field-label">直す前</span>
            <input
              type="text"
              value={from}
              maxLength={MAX_RULE_CHARS}
              autoFocus
              onChange={(e) => changeWords(() => setFrom(e.target.value))}
            />
          </label>
          <ArrowRight className="word-arrow" size={18} strokeWidth={1.8} aria-hidden />
          <label className="field">
            <span className="field-label">直した後（空なら消す）</span>
            <input
              type="text"
              value={to}
              maxLength={MAX_RULE_CHARS}
              onChange={(e) => changeWords(() => setTo(e.target.value))}
            />
          </label>
        </div>
        <SpanField groups={groups} span={span} onChange={setSpan} />

        {error && <InlineError message={error} />}
        {from !== "" && !error && (
          <Found
            found={found}
            words={{ from, to }}
            count={count}
            excluded={excluded}
            onToggle={toggle}
            onOpenLine={onOpenLine}
          />
        )}
        {canWait && <p className="help">録音中なので、これから届く行にも当たります。</p>}

        <div className="dialog-actions">
          <button type="button" className="btn" onClick={onClose}>
            やめる
          </button>
          <button
            type="submit"
            className="btn btn-main"
            disabled={isBusy || (count.lines === 0 && !canWait)}
          >
            <Replace size={18} strokeWidth={1.8} aria-hidden />
            <span>
              {count.lines === 0 && canWait ? "これから届く行に当てる" : `${count.places}か所を直す`}
            </span>
          </button>
        </div>
      </form>

      {session.rules.length > 0 && (
        <AppliedRules
          rules={session.rules}
          isBusy={isBusy}
          onRemove={(rule) =>
            void run(async () => {
              await minutes.removeCorrection(id, rule.id);
            })
          }
        />
      )}
    </Dialog>
  );
}

/** 当てる範囲：全体か、選んだ行から行まで */
function SpanField({
  groups,
  span,
  onChange,
}: {
  readonly groups: readonly LineGroup[];
  readonly span: LineSpan | null;
  readonly onChange: (span: LineSpan | null) => void;
}) {
  const lines = groups.flatMap((group) => group.lines);
  if (lines.length === 0) {
    return null;
  }
  const whole = { firstSegmentId: lines[0].id, lastSegmentId: lines[lines.length - 1].id };
  return (
    <fieldset className="span-field">
      <legend className="field-label">範囲</legend>
      <label className="span-choice">
        <input type="radio" name="span" checked={span === null} onChange={() => onChange(null)} />
        議事録の全体
      </label>
      <label className="span-choice">
        <input type="radio" name="span" checked={span !== null} onChange={() => onChange(whole)} />
        行を選ぶ
      </label>
      {span && (
        <div className="field-row span-lines">
          <LineSelect
            label="ここから"
            groups={groups}
            value={span.firstSegmentId}
            onChange={(firstSegmentId) => onChange({ ...span, firstSegmentId })}
          />
          <LineSelect
            label="ここまで"
            groups={groups}
            value={span.lastSegmentId}
            onChange={(lastSegmentId) => onChange({ ...span, lastSegmentId })}
          />
        </div>
      )}
    </fieldset>
  );
}

function LineSelect({
  label,
  groups,
  value,
  onChange,
}: {
  readonly label: string;
  readonly groups: readonly LineGroup[];
  readonly value: string;
  readonly onChange: (lineId: string) => void;
}) {
  return (
    <label className="field">
      <span className="field-label">{label}</span>
      <select value={value} onChange={(e) => onChange(e.target.value)}>
        {groups.map((group) => {
          const options = group.lines.map((line) => (
            <option key={line.id} value={line.id}>
              {line.label}
            </option>
          ));
          return group.title === null ? (
            options
          ) : (
            <optgroup key={group.lines[0].id} label={group.title}>
              {options}
            </optgroup>
          );
        })}
      </select>
    </label>
  );
}

function Found({
  found,
  words,
  count,
  excluded,
  onToggle,
  onOpenLine,
}: {
  readonly found: CorrectionPreview | null;
  readonly words: Words;
  readonly count: { readonly places: number; readonly lines: number };
  readonly excluded: ReadonlySet<string>;
  readonly onToggle: (lineId: string) => void;
  readonly onOpenLine: (lineId: string) => void;
}) {
  if (!found) {
    return (
      <p className="found-count" role="status">
        <LoaderCircle className="spin" size={18} strokeWidth={1.8} aria-hidden />
        探しています…
      </p>
    );
  }
  const lockedPlaces = found.locked.reduce((sum, one) => sum + one.places, 0);
  return (
    <>
      <p className="found-count" role="status">
        <strong>{count.places}</strong>か所（{count.lines}行）
        {found.hits.length > count.lines && `・外した行 ${found.hits.length - count.lines}`}
      </p>
      {found.hits.length > 0 && (
        <ul className="hits" aria-label="直す行">
          {found.hits.map((hit) => (
            <Hit
              key={hit.segmentId}
              hit={hit}
              words={words}
              isIncluded={!excluded.has(hit.segmentId)}
              onToggle={() => onToggle(hit.segmentId)}
            />
          ))}
        </ul>
      )}
      {lockedPlaces > 0 && (
        <p className="locked-hits">
          <Lock size={16} strokeWidth={2} aria-hidden />
          <span>自分で直した行にも{lockedPlaces}か所あります。自動では変えません。開いて直す：</span>
          {found.locked.map((one) => (
            <button
              key={one.segmentId}
              type="button"
              className="btn btn-small"
              onClick={() => onOpenLine(one.segmentId)}
            >
              {formatClock(one.startMs)}
            </button>
          ))}
        </p>
      )}
    </>
  );
}

function Hit({
  hit,
  words,
  isIncluded,
  onToggle,
}: {
  readonly hit: CorrectionHit;
  readonly words: Words;
  readonly isIncluded: boolean;
  readonly onToggle: () => void;
}) {
  return (
    <li>
      <label className="hit">
        <input type="checkbox" checked={isIncluded} onChange={onToggle} />
        <span className="line-time">{formatClock(hit.startMs)}</span>
        <span className="hit-text">
          {changedParts(hit.before, words.from, words.to).map((part, index) =>
            part.type === "same" ? (
              <span key={index}>{part.text}</span>
            ) : (
              <span key={index}>
                <del>{words.from}</del>
                <ins>{words.to}</ins>
              </span>
            )
          )}
        </span>
      </label>
    </li>
  );
}

/** 当てている一括修正。1つずつ取り消せる */
function AppliedRules({
  rules,
  isBusy,
  onRemove,
}: {
  readonly rules: readonly RuleView[];
  readonly isBusy: boolean;
  readonly onRemove: (rule: RuleView) => void;
}) {
  return (
    <section className="applied" aria-label="この議事録に当てている一括修正">
      <h3 className="field-label">この議事録に当てている一括修正</h3>
      <ul>
        {rules.map((rule) => (
          <li key={rule.id}>
            <span>
              「{rule.from}」→「{rule.to}」{rule.isPartial && "（一部の行）"}
            </span>
            <button
              type="button"
              className="btn btn-small"
              disabled={isBusy}
              onClick={() => onRemove(rule)}
            >
              <Undo2 size={18} strokeWidth={1.8} aria-hidden />
              <span>取り消す</span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
