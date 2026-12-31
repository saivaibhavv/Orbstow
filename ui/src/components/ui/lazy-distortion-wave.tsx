import { lazy, Suspense, type ReactNode } from "react";
import { EffectsErrorBoundary, hasWebGLSupport } from "./webgl-boundary";

const LazyDistortionWaveInner = lazy(() =>
  import("distortion-waves").then((m) => ({
    default: m.DistortionWave,
  }))
);

export type DistortionWaveHandleLike = {
  play: (opts?: { source?: Element | null }) => void;
};

/**
 * Dynamically loads the REAL `distortion-waves` WebGL2 component only when Effects mode = "full".
 * Falls back cleanly to plain children if WebGL2 fails or is unsupported.
 */
export function SafeDistortionWave({
  enabled,
  palette,
  waveRef,
  sourceRef,
  overlay,
  children,
}: {
  enabled: boolean;
  palette: "green" | "ocean" | "sunset" | "colorful" | "mono";
  waveRef: React.RefObject<DistortionWaveHandleLike | null>;
  sourceRef: React.RefObject<HTMLElement | null>;
  overlay: ReactNode;
  children: ReactNode;
}) {
  if (!enabled || !hasWebGLSupport()) {
    return <div className="relative">{children}</div>;
  }

  return (
    <EffectsErrorBoundary fallback={<div className="relative">{children}</div>}>
      <Suspense fallback={<div className="relative">{children}</div>}>
        <LazyDistortionWaveInner
          ref={waveRef as never}
          type="center"
          palette={palette}
          source={sourceRef}
          prewarm={false}
          live={false}
          reducedMotion="system"
          cornerRadius={16}
          className="w-full overflow-hidden rounded-[16px]"
          overlay={overlay}
        >
          {children}
        </LazyDistortionWaveInner>
      </Suspense>
    </EffectsErrorBoundary>
  );
}
