import { useState, type ReactNode } from "react";
import { useEffectsMode } from "../../lib/effects";
import { cn } from "../../lib/utils";
import { Button, type ButtonProps } from "./button";

export type WavePalette = "green" | "ocean" | "sunset" | "colorful" | "mono";

const PALETTE_RING: Record<WavePalette, string> = {
  green: "rgba(16, 185, 129, 0.55)",
  ocean: "rgba(14, 165, 233, 0.55)",
  sunset: "rgba(245, 158, 11, 0.55)",
  colorful: "rgba(139, 92, 246, 0.55)",
  mono: "rgba(161, 161, 161, 0.45)",
};

/**
 * Lightweight, razor-sharp wave-reward button.
 * Fires a zero-WebGL, GPU-composited radial wave reward *outside* the button text so
 * labels never clip, distort, or ghost and memory stays tiny even with many buttons.
 * (The full WebGL2 `DistortionWave` is reserved for the Hero Drive Capsule surface
 * with `overlay` keeping all controls sharp — exactly as `libraries.dev/waves` intends.)
 */
export function WaveButton({
  palette = "green",
  waveType: _waveType,
  onClick,
  className,
  children,
  ...buttonProps
}: ButtonProps & {
  palette?: WavePalette;
  waveType?: "center" | "horizontal" | "vertical";
  children?: ReactNode;
}) {
  const { mode: effectsMode } = useEffectsMode();
  const [pulseId, setPulseId] = useState(0);

  return (
    <span className={cn("relative inline-flex", className)}>
      {effectsMode !== "none" && pulseId > 0 && (
        <span
          key={pulseId}
          aria-hidden="true"
          className="td-wave-ring pointer-events-none absolute inset-0 rounded-[10px]"
          style={{ ["--td-wave-color" as string]: PALETTE_RING[palette] }}
        />
      )}
      <Button
        {...buttonProps}
        className={cn("w-full", className?.includes("flex-1") && "flex-1")}
        onClick={(e) => {
          setPulseId((n) => n + 1);
          onClick?.(e);
        }}
      >
        {children}
      </Button>
    </span>
  );
}
