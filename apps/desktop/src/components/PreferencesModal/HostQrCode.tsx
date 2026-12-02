import type { QrMatrix } from "@/types/libraryHost";
import "./HostQrCode.css";

/**
 * A code the library host shows for a device to scan: dark modules on
 * light, whatever the theme, with the 4-module quiet zone.
 */
export function HostQrCode({
  matrix,
  label,
}: {
  matrix: QrMatrix;
  label: string;
}) {
  const quiet = 4;
  const span = matrix.size + quiet * 2;
  let path = "";
  matrix.modules.forEach((dark, i) => {
    if (!dark) return;
    const x = (i % matrix.size) + quiet;
    const y = Math.floor(i / matrix.size) + quiet;
    path += `M${x} ${y}h1v1h-1z`;
  });
  return (
    <svg
      className="host-qr"
      viewBox={`0 0 ${span} ${span}`}
      role="img"
      aria-label={label}
      shapeRendering="crispEdges"
    >
      <rect width={span} height={span} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  );
}
