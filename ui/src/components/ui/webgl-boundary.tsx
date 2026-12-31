import { Component, type ErrorInfo, type ReactNode } from "react";

/** Detects safely whether WebGL2/WebGL is available without spamming contexts. */
export function hasWebGLSupport(): boolean {
  try {
    const canvas = document.createElement("canvas");
    const gl = canvas.getContext("webgl2") || canvas.getContext("webgl");
    const ok = Boolean(gl);
    if (gl && "getExtension" in gl) {
      const ext = gl.getExtension("WEBGL_lose_context");
      ext?.loseContext();
    }
    return ok;
  } catch {
    return false;
  }
}

/** Prevents a WebGL shader crash inside an optional libraries.dev component from crashing the app. */
export class EffectsErrorBoundary extends Component<
  { fallback: ReactNode; children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }

  componentDidCatch(_err: Error, _info: ErrorInfo) {
    // Gracefully downgrade to fallback UI without crashing
  }

  render() {
    if (this.state.failed) return this.props.fallback;
    return this.props.children;
  }
}
