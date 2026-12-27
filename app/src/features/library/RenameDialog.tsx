import { useEffect, useState } from "react";
import { Check } from "lucide-react";

import { toAppError } from "../../domain/minutesDisplay";
import type { SessionSummary } from "../../generated/SessionSummary";
import { minutes } from "../../infra/tauriBridge";
import { Dialog } from "../shell/Dialog";
import { InlineError } from "../shell/Notices";
import { CourseField, TitleField } from "./fields";

/** 名前と授業名を変える窓 */
export function RenameDialog({
  summary,
  onRenamed,
  onClose,
}: {
  readonly summary: SessionSummary;
  readonly onRenamed: (summary: SessionSummary) => void;
  readonly onClose: () => void;
}) {
  const [title, setTitle] = useState(summary.title);
  const [courseName, setCourseName] = useState(summary.courseName ?? "");
  const [courses, setCourses] = useState<readonly string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  useEffect(() => void minutes.listCourses().then(setCourses, () => undefined), []);

  async function save(event: React.FormEvent) {
    event.preventDefault();
    setIsBusy(true);
    setError(null);
    try {
      onRenamed(await minutes.renameSession(summary.id, title, courseName.trim() || null));
      onClose();
    } catch (reason) {
      setError(toAppError(reason).message);
      setIsBusy(false);
    }
  }

  return (
    <Dialog title="名前と授業名を変える" onClose={onClose}>
      <form className="dialog-form" onSubmit={(event) => void save(event)}>
        <TitleField label="録音の名前" value={title} onChange={setTitle} />
        <CourseField value={courseName} courses={courses} onChange={setCourseName} />
        <p className="help">保存先のフォルダの名前は変わりません。</p>
        {error && <InlineError message={error} />}
        <div className="dialog-actions">
          <button type="button" className="btn" onClick={onClose}>
            やめる
          </button>
          <button type="submit" className="btn btn-main" disabled={isBusy}>
            <Check size={18} strokeWidth={1.8} aria-hidden />
            <span>変更する</span>
          </button>
        </div>
      </form>
    </Dialog>
  );
}
