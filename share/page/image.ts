// A picture that can be made larger, moved and turned.
import { h, tool } from "./dom";

const MAX = 8;

export interface Picture {
  root: HTMLElement;
  stop(): void;
}

export function picture(img: HTMLImageElement, step: (d: number) => void): Picture {
  const end = new AbortController();
  const { signal } = end;
  let [zoom, x, y, turn] = [1, 0, 0, 0];
  const percent = h("button", { type: "button", class: "tool wide", title: "Fit to the window", onclick: () => reset() });
  const box = h("div", { class: "canvas", tabindex: 0, "aria-label": img.alt }, img);
  const tools = h(
    "div",
    { class: "pill", role: "toolbar", "aria-label": "Picture" },
    tool("minus", "Smaller", () => scale(zoom / 1.5)),
    percent,
    tool("plus", "Larger", () => scale(zoom * 1.5)),
    h("i", { class: "cut" }),
    tool("turn", "Turn", () => rotate()),
  );
  img.draggable = false;

  /** Size in the window without enlarging it. Small pictures keep their own size. */
  const fit = () => {
    const [w, t] = turn % 180 ? [img.naturalHeight, img.naturalWidth] : [img.naturalWidth, img.naturalHeight];
    // Drawings without a size of their own fill the window.
    return w && t ? Math.min(1, box.clientWidth / w, box.clientHeight / t) : 1;
  };
  const draw = (smooth = false) => {
    const f = fit();
    const [w, t] = [img.naturalWidth * f * zoom, img.naturalHeight * f * zoom];
    const [seenW, seenH] = turn % 180 ? [t, w] : [w, t];
    const [mx, my] = [Math.max(0, (seenW - box.clientWidth) / 2), Math.max(0, (seenH - box.clientHeight) / 2)];
    x = Math.max(-mx, Math.min(mx, x));
    y = Math.max(-my, Math.min(my, y));
    img.style.width = `${img.naturalWidth * f}px`;
    img.style.transition = smooth ? "" : "none";
    img.style.transform = `translate(${x}px, ${y}px) scale(${zoom}) rotate(${turn}deg)`;
    box.classList.toggle("large", zoom > 1);
    percent.textContent = `${Math.round(f * zoom * 100)} %`;
  };
  /** The point under the mouse stays where it is. */
  const scale = (to: number, at?: { clientX: number; clientY: number }, smooth = true) => {
    const next = Math.max(1, Math.min(Math.max(MAX, 3 / fit()), to));
    if (at) {
      const r = box.getBoundingClientRect();
      const [px, py] = [at.clientX - r.left - r.width / 2, at.clientY - r.top - r.height / 2];
      x = px - ((px - x) * next) / zoom;
      y = py - ((py - y) * next) / zoom;
    } else {
      x *= next / zoom;
      y *= next / zoom;
    }
    zoom = next;
    draw(smooth);
  };
  const reset = () => {
    [zoom, x, y] = [1, 0, 0];
    draw(true);
  };
  const rotate = () => {
    turn += 90;
    [zoom, x, y] = [1, 0, 0];
    draw(true);
  };

  box.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      scale(zoom * Math.exp(-e.deltaY * (e.deltaMode ? 0.05 : e.ctrlKey ? 0.01 : 0.002)), e, false);
    },
    { signal, passive: false },
  );
  box.addEventListener("dblclick", (e) => (zoom > 1 ? reset() : scale(Math.max(2.5, 1 / fit()), e)), { signal });

  const hands = new Map<number, PointerEvent>();
  let first: { x: number; y: number; time: number } | null = null;
  box.addEventListener(
    "pointerdown",
    (e) => {
      if (e.button) return;
      box.setPointerCapture(e.pointerId);
      hands.set(e.pointerId, e);
      first = hands.size === 1 ? { x: e.clientX, y: e.clientY, time: e.timeStamp } : null;
    },
    { signal },
  );
  box.addEventListener(
    "pointermove",
    (e) => {
      const old = hands.get(e.pointerId);
      if (!old) return;
      const other = [...hands.values()].find((p) => p.pointerId !== e.pointerId);
      if (other) {
        const apart = (p: PointerEvent) => Math.hypot(p.clientX - other.clientX, p.clientY - other.clientY);
        const middle = { clientX: (e.clientX + other.clientX) / 2, clientY: (e.clientY + other.clientY) / 2 };
        scale((zoom * apart(e)) / Math.max(1, apart(old)), middle, false);
      } else if (zoom > 1) {
        x += e.clientX - old.clientX;
        y += e.clientY - old.clientY;
        draw();
      }
      hands.set(e.pointerId, e);
    },
    { signal },
  );
  const up = (e: PointerEvent) => {
    hands.delete(e.pointerId);
    if (!first || e.type !== "pointerup" || e.pointerType !== "touch" || zoom > 1) return;
    const [dx, dy] = [e.clientX - first.x, e.clientY - first.y];
    if (Math.abs(dx) > 50 && Math.abs(dx) > 2 * Math.abs(dy) && e.timeStamp - first.time < 600) step(dx < 0 ? 1 : -1);
  };
  box.addEventListener("pointerup", up, { signal });
  box.addEventListener("pointercancel", up, { signal });
  addEventListener(
    "keydown",
    (e) => {
      if (e.ctrlKey || e.altKey || e.metaKey || e.target instanceof HTMLInputElement) return;
      if (e.key === "+" || e.key === "=") scale(zoom * 1.5);
      else if (e.key === "-") scale(zoom / 1.5);
      else if (e.key === "0") reset();
      else if (e.key.toLowerCase() === "r") rotate();
      else return;
      e.preventDefault();
    },
    { signal },
  );
  const size = new ResizeObserver(() => draw());
  size.observe(box);
  return {
    root: h("div", { class: "picture" }, box, tools),
    stop() {
      end.abort();
      size.disconnect();
    },
  };
}
