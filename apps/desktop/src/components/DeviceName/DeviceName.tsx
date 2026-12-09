import "./DeviceName.css";

/**
 * A device's name inside a sentence. The device chose it, so it is plain
 * text, isolated from the words around it so right-to-left or control
 * characters can't reorder the sentence. The full name is in the tooltip.
 *
 * `truncate` keeps it to one line with an ellipsis; otherwise it wraps
 * anywhere, since 64 wide characters fit the length check.
 */
export function DeviceName({
  name,
  truncate = false,
}: {
  name: string;
  truncate?: boolean;
}) {
  return (
    <bdi
      className={["device-name", truncate && "device-name--truncate"]
        .filter(Boolean)
        .join(" ")}
      title={name}
      data-testid="device-name"
    >
      {name}
    </bdi>
  );
}
