// The optional effects. Their libraries are loaded on first use, and any problem with the graphics
// card falls back to the plain view.
import { BorderBeam } from "border-beam";
import { Component, lazy, Suspense, useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from "react";
import type { DistortionWaveHandle } from "distortion-waves";
import { cn } from "@/knowns/lib/utils";
import { useEffects } from "@/lib/effects";
import { useDark } from "@/lib/theme";

const DistortionWave = lazy(() => import("distortion-waves").then((m) => ({ default: m.DistortionWave })));

let webgl: boolean | undefined;
function hasWebgl() {
  if (webgl === undefined) {
    const gl = document.createElement("canvas").getContext("webgl2");
    webgl = gl !== null;
    gl?.getExtension("WEBGL_lose_context")?.loseContext(); // browsers allow only a few at a time
  }
  return webgl;
}

class Fallback extends Component<{ fallback: ReactNode; children: ReactNode }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/**
 * True when nothing happened for 8 seconds or the window is in the background. The travelling light
 * redraws the whole card for every frame, which would keep a processor core busy all day.
 */
function useRest(on: boolean, why: unknown) {
  const [rest, setRest] = useState(false);
  const wake = useRef(() => {});
  useEffect(() => {
    if (!on) return;
    let timer = 0;
    const sleep = () => setRest(true);
    wake.current = () => {
      setRest(false);
      clearTimeout(timer);
      timer = window.setTimeout(sleep, 8000);
    };
    const start = wake.current;
    start();
    window.addEventListener("focus", start);
    window.addEventListener("blur", sleep);
    return () => {
      wake.current = () => {};
      clearTimeout(timer);
      window.removeEventListener("focus", start);
      window.removeEventListener("blur", sleep);
    };
  }, [on, why]);
  return { rest: on && rest, wake: () => wake.current() };
}

/** Light along the border of a mounted drive or a field that is being typed in. It travels when
    something happens and then stays where it is. */
export function Beam({
  active,
  line,
  color = "colorful",
  className,
  children,
}: {
  active: boolean;
  line?: boolean;
  color?: "colorful" | "ocean" | "mono" | "sunset";
  className?: string;
  children: ReactNode;
}) {
  const [effects, dark] = [useEffects(), useDark()];
  const { rest, wake } = useRest(active && effects !== "none", color);
  if (effects === "none") return <div className={className}>{children}</div>;
  return (
    <BorderBeam
      active={active}
      size={line ? "line" : "md"}
      colorVariant={color}
      theme={dark ? "dark" : "light"}
      strength={line ? 0.8 : 0.65}
      duration={line ? 3.1 : effects === "full" ? 4 : 7}
      staticColors={effects === "minimal"}
      className={cn(className, rest && "td-rest")}
      onPointerMove={wake}
      onKeyDown={wake}
    >
      {children}
    </BorderBeam>
  );
}

export interface WaveHandle {
  play: (from: HTMLElement | null) => void;
}

/** A wave of colour that runs over the card once, as the reward for connecting a drive. */
export function Wave({ ref, className, children }: { ref: Ref<WaveHandle>; className?: string; children: ReactNode }) {
  const effects = useEffects();
  const inner = useRef<DistortionWaveHandle>(null);
  useImperativeHandle(ref, () => ({
    play: (from) => inner.current?.play({ source: from ?? undefined }),
  }));
  const plain = <div className={cn("overflow-hidden", className)}>{children}</div>;
  if (effects !== "full" || !hasWebgl()) return plain;
  return (
    <Fallback fallback={plain}>
      <Suspense fallback={plain}>
        <DistortionWave ref={inner} type="center" palette="colorful" live="animations" className={cn("td-wave overflow-hidden", className)}>
          {children}
        </DistortionWave>
      </Suspense>
    </Fallback>
  );
}

const CELLS = Array.from({ length: 16 }, (_, i) => ({ animationDelay: `${-((i * 7) % 16) * 110}ms` }));

/** A mosaic that develops behind an icon while files of that kind are being transferred. */
export function Developing({ active, className, children }: { active: boolean; className?: string; children: ReactNode }) {
  const effects = useEffects();
  return (
    <span className={cn("relative overflow-hidden", className)}>
      {active && effects !== "none" && (
        <span aria-hidden="true" className="absolute inset-0 grid grid-cols-4 grid-rows-4">
          {CELLS.map((style, i) => (
            <span key={i} className="td-cell bg-current" style={style} />
          ))}
        </span>
      )}
      <span className="relative">{children}</span>
    </span>
  );
}
