import { lazy, Suspense, type ReactNode } from "react";
import { EffectsErrorBoundary, hasWebGLSupport } from "./webgl-boundary";

const LazyImageGenInner = lazy(() =>
  import("img-fx").then((m) => ({
    default: m.ImageGeneration,
  }))
);

/**
 * Dynamically loads the REAL `img-fx` (`libraries.dev/image`) WebGL pixel-mosaic generator
 * only when Effects mode = "full". Wrapped in an ErrorBoundary so WebGL context limits
 * can never crash the app.
 */
export function SafeImageGeneration({
  enabled,
  preset,
  images,
  fallback,
}: {
  enabled: boolean;
  preset: "pixels-organic" | "pixels-mechanic";
  images: string[];
  fallback: ReactNode;
}) {
  if (!enabled || !hasWebGLSupport()) {
    return <>{fallback}</>;
  }

  return (
    <EffectsErrorBoundary fallback={<>{fallback}</>}>
      <Suspense fallback={<>{fallback}</>}>
        <LazyImageGenInner
          preset={preset}
          images={images}
          autoReveal
          revealInitialDelay={[0.2, 0.5]}
          revealHoldMs={[4000, 5600]}
          revealFadeOutMs={320}
          borderRadius={12}
          className="h-full w-full"
        >
          <div className="h-[140px] w-full rounded-[12px] bg-card" />
        </LazyImageGenInner>
      </Suspense>
    </EffectsErrorBoundary>
  );
}
