export const MOTION = {
  fast: 120,
  base: 180,
  slow: 280,
  travel: 420,
  celebrate: 760,
  glide: 410,
  pop: 670,
} as const;

export const SPRING = {
  glide: { stiffness: 380, damping: 34 },
  pop: { stiffness: 500, damping: 18 },
} as const;

export function prefersReducedMotion(): boolean {
  if (typeof document !== "undefined" && document.documentElement.dataset.reducedMotion === "true") {
    return true;
  }
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  }
  return false;
}

export interface SpringConfig {
  stiffness: number;
  damping: number;
  mass?: number;
  rest?: number;
}

export interface SpringHandle {
  readonly value: number;
  readonly velocity: number;
  set: (target: number, opts?: { velocity?: number }) => void;
  jump: (value: number) => void;
  stop: () => void;
}

/** Lightweight rAF spring matching Knowns UI's glide/pop physics. */
export function createSpring(
  initial: number,
  options: { config: SpringConfig; onUpdate: (value: number) => void }
): SpringHandle {
  let value = initial;
  let velocity = 0;
  let target = initial;
  let rafId = 0;
  let lastTime = 0;
  const { stiffness, damping, mass = 1, rest = 0.05 } = options.config;

  const stop = () => {
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = 0;
    }
    lastTime = 0;
  };

  const step = (now: number) => {
    if (!lastTime) lastTime = now;
    const dt = Math.min(0.032, (now - lastTime) / 1000);
    lastTime = now;

    const disp = value - target;
    const force = -stiffness * disp - damping * velocity;
    velocity += (force / mass) * dt;
    value += velocity * dt;

    if (Math.abs(disp) <= rest && Math.abs(velocity) <= rest) {
      value = target;
      velocity = 0;
      options.onUpdate(value);
      stop();
      return;
    }
    options.onUpdate(value);
    rafId = requestAnimationFrame(step);
  };

  return {
    get value() {
      return value;
    },
    get velocity() {
      return velocity;
    },
    set(nextTarget, opts) {
      target = nextTarget;
      if (opts?.velocity !== undefined) velocity = opts.velocity;
      if (prefersReducedMotion()) {
        value = target;
        velocity = 0;
        options.onUpdate(value);
        stop();
        return;
      }
      if (!rafId) {
        lastTime = 0;
        rafId = requestAnimationFrame(step);
      }
    },
    jump(nextValue) {
      stop();
      value = nextValue;
      target = nextValue;
      velocity = 0;
      options.onUpdate(value);
    },
    stop,
  };
}
