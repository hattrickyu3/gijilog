import { useId } from "react";

/** 題名と授業名の長さの上限。Rust 側（MAX_TITLE_CHARS など）と同じ */
const MAX_NAME = 100;

export function TitleField({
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
      <input
        type="text"
        value={value}
        maxLength={MAX_NAME}
        onChange={(e) => onChange(e.target.value)}
      />
    </label>
  );
}

/** 授業名。前に使った名前から選ぶことも、新しく書くこともできる */
export function CourseField({
  label = "授業名・会議名（空でもよい）",
  value,
  courses,
  onChange,
}: {
  readonly label?: string;
  readonly value: string;
  readonly courses: readonly string[];
  readonly onChange: (value: string) => void;
}) {
  const listId = useId();
  return (
    <label className="field">
      <span className="field-label">{label}</span>
      <input
        type="text"
        value={value}
        maxLength={MAX_NAME}
        list={listId}
        onChange={(e) => onChange(e.target.value)}
      />
      <datalist id={listId}>
        {courses.map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
    </label>
  );
}
