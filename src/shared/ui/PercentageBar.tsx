export function PercentageBar({
  value,
  label,
  fillClassName,
}: {
  value: number;
  label: string;
  fillClassName: string;
}) {
  return (
    <div
      className="mt-1.5 h-1 overflow-hidden rounded-full bg-content/10"
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(value)}
    >
      <span
        className={`block h-full rounded-full transition-[width] duration-300 ${fillClassName}`}
        style={{ width: `${value}%` }}
      />
    </div>
  );
}
