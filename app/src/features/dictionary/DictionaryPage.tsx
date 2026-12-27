import { useEffect, useState } from "react";
import { BookOpen, LoaderCircle, Pencil, Plus, Search, Trash2 } from "lucide-react";

import { joinWords, searchEntries, whyNotHeard } from "../../domain/dictionary";
import { toAppError } from "../../domain/minutesDisplay";
import type { DictionaryEntryView } from "../../generated/DictionaryEntryView";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";
import { Switch } from "../shell/Switch";
import { EntryDialog } from "./EntryDialog";

/** S4 辞書。聞き取りが間違えやすい言葉の、正しい書き方を登録する */
export function DictionaryPage() {
  const [entries, setEntries] = useState<readonly DictionaryEntryView[] | null>(null);
  const [query, setQuery] = useState("");
  const [error, setError] = useState<string | null>(null);
  /** 開いている窓。追加の時は entry が null */
  const [editing, setEditing] = useState<{ readonly entry: DictionaryEntryView | null } | null>(null);
  const [deleting, setDeleting] = useState<DictionaryEntryView | null>(null);
  useEffect(() => {
    minutes.dictionary().then(setEntries, (reason) => setError(toAppError(reason).message));
  }, []);

  function keep(saved: DictionaryEntryView) {
    setEntries((shown) => {
      const isKnown = shown?.some((one) => one.id === saved.id);
      return isKnown
        ? shown!.map((one) => (one.id === saved.id ? saved : one))
        : [...(shown ?? []), saved];
    });
  }

  function turn(entry: DictionaryEntryView, enabled: boolean) {
    const { createdAt: _, listening: __, ...rest } = entry;
    setError(null);
    minutes
      .saveEntry({ ...rest, enabled })
      .then(keep, (reason) => setError(toAppError(reason).message));
  }

  const found = searchEntries(entries ?? [], query);
  return (
    <div className="page">
      <header className="page-header">
        <h1>
          辞書{entries && entries.length > 0 && <span>{entries.length}語</span>}
        </h1>
        {entries && (
          <div className="header-actions">
            <button
              type="button"
              className="btn btn-main"
              onClick={() => setEditing({ entry: null })}
            >
              <Plus size={18} strokeWidth={1.8} aria-hidden />
              <span>言葉を追加</span>
            </button>
          </div>
        )}
      </header>
      <p className="lead">
        登録した言葉は、これから録る録音と、録音中の録音で自動で直ります。録り終えた録音は、その録音の「…」にある「辞書を当て直す」を押すまで変わりません。
      </p>

      {error && <InlineError message={error} />}
      {!entries && !error && (
        <div className="empty" role="status">
          <LoaderCircle className="spin" size={24} strokeWidth={1.8} aria-hidden />
          <p>辞書を読み込んでいます…</p>
        </div>
      )}
      {entries?.length === 0 && (
        <div className="empty">
          <BookOpen size={24} strokeWidth={1.8} aria-hidden />
          <p>
            まだ言葉がありません。専門用語や人の名前を追加するか、議事録で言葉を直した後に「辞書の候補」から入れてください。
          </p>
        </div>
      )}
      {entries && entries.length > 0 && (
        <>
          <label className="search">
            <Search size={18} strokeWidth={1.8} aria-hidden />
            <input
              type="search"
              aria-label="辞書の言葉を探す"
              placeholder="言葉を探す"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          {found.length === 0 ? (
            <p className="empty">「{query.trim()}」に当てはまる言葉はありません。</p>
          ) : (
            <table className="library words">
              <thead>
                <tr>
                  <th scope="col">正しい表記</th>
                  <th scope="col">読み</th>
                  <th scope="col">間違える書き方</th>
                  <th scope="col">使う範囲</th>
                  <th scope="col">使う</th>
                  <th scope="col">
                    <span className="visually-hidden">操作</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {found.map((entry) => (
                  <EntryRow
                    key={entry.id}
                    entry={entry}
                    onTurn={(enabled) => turn(entry, enabled)}
                    onEdit={() => setEditing({ entry })}
                    onDelete={() => setDeleting(entry)}
                  />
                ))}
              </tbody>
            </table>
          )}
        </>
      )}

      {editing && (
        <EntryDialog entry={editing.entry} onSaved={keep} onClose={() => setEditing(null)} />
      )}
      {deleting && (
        <DeleteEntryDialog
          entry={deleting}
          onDeleted={() =>
            setEntries((shown) => shown && shown.filter((one) => one.id !== deleting.id))
          }
          onClose={() => setDeleting(null)}
        />
      )}
    </div>
  );
}

function EntryRow({
  entry,
  onTurn,
  onEdit,
  onDelete,
}: {
  readonly entry: DictionaryEntryView;
  readonly onTurn: (enabled: boolean) => void;
  readonly onEdit: () => void;
  readonly onDelete: () => void;
}) {
  const note = whyNotHeard(entry);
  return (
    <tr>
      <td className="word-surface">
        {entry.surface}
        {note && <span className="word-note">{note}</span>}
      </td>
      <td className="word-list" data-label="読み">
        {joinWords(entry.readings) || "―"}
      </td>
      <td className="word-list" data-label="間違える書き方">
        {joinWords(entry.variants) || "―"}
      </td>
      <td className="word-list" data-label="使う範囲">
        {entry.courseName ?? "全体"}
      </td>
      <td>
        <Switch label={`「${entry.surface}」を使う`} isOn={entry.enabled} onTurn={onTurn} />
      </td>
      <td className="library-actions">
        <button
          type="button"
          className="btn-icon"
          aria-label={`「${entry.surface}」を直す`}
          title="直す"
          onClick={onEdit}
        >
          <Pencil size={18} strokeWidth={1.8} aria-hidden />
        </button>
        <button
          type="button"
          className="btn-icon text-error"
          aria-label={`「${entry.surface}」を消す`}
          title="消す"
          onClick={onDelete}
        >
          <Trash2 size={18} strokeWidth={1.8} aria-hidden />
        </button>
      </td>
    </tr>
  );
}

function DeleteEntryDialog({
  entry,
  onDeleted,
  onClose,
}: {
  readonly entry: DictionaryEntryView;
  readonly onDeleted: () => void;
  readonly onClose: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);

  async function remove() {
    setIsBusy(true);
    setError(null);
    try {
      await minutes.deleteEntry(entry.id);
      onDeleted();
      onClose();
    } catch (reason) {
      setError(toAppError(reason).message);
      setIsBusy(false);
    }
  }

  return (
    <Dialog title={`「${entry.surface}」を辞書から消しますか`} onClose={onClose}>
      <p>
        読みと間違える書き方も一緒に消えます。元に戻せません。少しの間だけ止めたい時は、「使う」をオフにしてください。
      </p>
      {error && <InlineError message={error} />}
      <div className="dialog-actions">
        <button type="button" className="btn" autoFocus onClick={onClose}>
          やめる
        </button>
        <button
          type="button"
          className="btn btn-danger"
          disabled={isBusy}
          onClick={() => void remove()}
        >
          <Trash2 size={18} strokeWidth={1.8} aria-hidden />
          <span>消す</span>
        </button>
      </div>
    </Dialog>
  );
}
