/** 横に並べた中から1つを選ぶボタンの列 */
export function ChoiceBar<Value extends string>({
  label,
  choices,
  chosen,
  isDisabled = false,
  onChoose,
}: {
  /** 何を選ぶか。画面の読み上げに使う */
  readonly label: string;
  readonly choices: readonly { readonly value: Value; readonly name: string }[];
  readonly chosen: Value | undefined;
  readonly isDisabled?: boolean;
  readonly onChoose: (value: Value) => void;
}) {
  return (
    <fieldset className="choice-bar" aria-label={label} disabled={isDisabled}>
      {choices.map(({ value, name }) => (
        <label key={value}>
          <input
            type="radio"
            name={label}
            checked={value === chosen}
            onChange={() => onChoose(value)}
          />
          <span>{name}</span>
        </label>
      ))}
    </fieldset>
  );
}
