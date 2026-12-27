/** 入・切の切り替え。丸いつまみが横に滑る */
export function Switch({
  label,
  isOn,
  onTurn,
}: {
  /** 何を切り替えるか。画面の読み上げに使う */
  readonly label: string;
  readonly isOn: boolean;
  readonly onTurn: (isOn: boolean) => void;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      className="switch"
      aria-label={label}
      title={isOn ? "オン" : "オフ"}
      checked={isOn}
      onChange={(event) => onTurn(event.target.checked)}
    />
  );
}
