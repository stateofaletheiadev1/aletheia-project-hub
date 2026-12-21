import Image from "next/image";
import shield from "../../../public/brand/shield.png";

// The shield from the State arms: the gold lion on navy, with a gold rim.
// Used at small sizes, where the full arms (minimum 64px) would lose detail.
export function Mark({ size = 24, className, title }: { size?: number; className?: string; title?: string }) {
  const height = Math.round((shield.height / shield.width) * size);
  return (
    <Image
      src={shield}
      alt={title ?? ""}
      aria-hidden={title ? undefined : true}
      width={size}
      height={height}
      sizes={`${size}px`}
      className={className}
    />
  );
}
