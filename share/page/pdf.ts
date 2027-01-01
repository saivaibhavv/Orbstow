import * as pdfjs from "pdfjs-dist";
import worker from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { h, tool } from "./dom";

pdfjs.GlobalWorkerOptions.workerSrc = worker;

const WIDEST = 980;
const [LEAST, MOST] = [0.5, 4];

export interface Book {
  /** What the visitor looks at, as page and part of it. */
  at(): number;
  stop(): void;
}

/** Shows a PDF page by page. Only what is on the screen is loaded and drawn. */
export async function showPdf(url: string, into: HTMLElement, from: number, copy: boolean): Promise<Book> {
  const loading = pdfjs.getDocument({
    url,
    rangeChunkSize: 512 * 1024,
    disableAutoFetch: true,
    isEvalSupported: false,
    cMapUrl: "/pdf/cmaps/",
    standardFontDataUrl: "/pdf/standard_fonts/",
    wasmUrl: "/pdf/wasm/",
    iccUrl: "/pdf/iccs/",
  } as Parameters<typeof pdfjs.getDocument>[0]);
  const doc = await loading.promise;
  const end = new AbortController();
  const { signal } = end;
  const box = h("div", { class: "pages", tabindex: 0, role: "document", "aria-label": `${doc.numPages} pages` });
  const first = (await doc.getPage(1)).getViewport({ scale: 1 });
  let zoom = 1;
  const width = () => Math.round(Math.min(box.clientWidth - 24, WIDEST) * zoom);
  const sheets = Array.from({ length: doc.numPages }, (_, i) => {
    const e = h("div", { class: "page", "aria-label": `Page ${i + 1}` });
    e.dataset.ratio = String(first.height / first.width);
    box.append(e);
    return e;
  });

  const field = h("input", { class: "number", inputmode: "numeric", "aria-label": "Page", value: 1, size: String(doc.numPages).length });
  const percent = h("button", { type: "button", class: "tool wide", title: "Fit to the window", onclick: () => scale(1) }, "100 %");
  const tools = h(
    "div",
    { class: "pill", role: "toolbar", "aria-label": "PDF" },
    h("label", { class: "count" }, field, h("span", {}, `/ ${doc.numPages}`)),
    h("i", { class: "cut" }),
    tool("minus", "Smaller", () => scale(zoom / 1.25)),
    percent,
    tool("plus", "Larger", () => scale(zoom * 1.25)),
  );
  into.replaceChildren(box, tools);

  const size = (e: HTMLElement) => {
    e.style.width = `${width()}px`;
    e.style.height = `${width() * Number(e.dataset.ratio)}px`;
  };
  sheets.forEach(size);
  const drawn = new Map<HTMLElement, number>();
  const visible = new Set<HTMLDivElement>();

  /** Page in the middle of the window, and how far into it. */
  const at = () => {
    const y = box.scrollTop + box.clientHeight / 3;
    let i = sheets.findIndex((s) => s.offsetTop + s.offsetHeight > y);
    if (i < 0) i = sheets.length - 1;
    return i + Math.max(0, Math.min(0.999, (y - sheets[i]!.offsetTop) / sheets[i]!.offsetHeight));
  };
  const show = (place: number) => {
    const s = sheets[Math.max(0, Math.min(sheets.length - 1, Math.floor(place)))]!;
    box.scrollTop = s.offsetTop + (place % 1) * s.offsetHeight - box.clientHeight / 3;
  };
  const open = (page: number) => {
    const s = sheets[Math.max(0, Math.min(sheets.length - 1, page - 1))];
    if (s) box.scrollTop = s.offsetTop - 16;
  };

  const links = async (page: pdfjs.PDFPageProxy, e: HTMLElement) => {
    const view = page.getViewport({ scale: 1 });
    for (const a of (await page.getAnnotations()) as { subtype: string; rect: number[]; url?: string; dest?: unknown }[]) {
      if (a.subtype !== "Link" || (!a.url && !a.dest)) continue;
      const [x1, y1] = view.convertToViewportPoint(a.rect[0]!, a.rect[1]!) as [number, number];
      const [x2, y2] = view.convertToViewportPoint(a.rect[2]!, a.rect[3]!) as [number, number];
      const part = (n: number, of: number) => `${(n / of) * 100}%`;
      const l = h("a", { class: "spot", "aria-label": a.url ?? "Go to the page" });
      Object.assign(l.style, {
        left: part(Math.min(x1, x2), view.width), top: part(Math.min(y1, y2), view.height),
        width: part(Math.abs(x2 - x1), view.width), height: part(Math.abs(y2 - y1), view.height),
      });
      if (a.url) Object.assign(l, { href: a.url, target: "_blank", rel: "noopener noreferrer", title: a.url });
      else {
        l.href = "#";
        l.onclick = async (ev) => {
          ev.preventDefault();
          const to = typeof a.dest === "string" ? await doc.getDestination(a.dest) : (a.dest as unknown[]);
          const ref = to?.[0];
          if (ref !== undefined && ref !== null) open(typeof ref === "number" ? ref + 1 : (await doc.getPageIndex(ref as Parameters<typeof doc.getPageIndex>[0])) + 1);
        };
      }
      e.append(l);
    }
  };

  const draw = async (e: HTMLDivElement) => {
    const w = width();
    if (drawn.get(e) === w) return;
    drawn.set(e, w);
    const page = await doc.getPage(sheets.indexOf(e) + 1);
    const one = page.getViewport({ scale: 1 });
    e.dataset.ratio = String(one.height / one.width);
    size(e);
    // Very large pages are drawn less sharp, because browsers limit the size of a canvas.
    const sharp = Math.min(2, devicePixelRatio, 4096 / w, 4096 / (w * (one.height / one.width)));
    const viewport = page.getViewport({ scale: (w / one.width) * sharp });
    const canvas = h("canvas", { width: Math.floor(viewport.width), height: Math.floor(viewport.height) });
    await page.render({ canvas, viewport }).promise;
    // Scrolled away or resized meanwhile.
    if (drawn.get(e) !== w || signal.aborted) return;
    const text = h("div", { class: "words" });
    e.replaceChildren(canvas, text);
    await links(page, e).catch((err) => console.warn(err));
    if (copy) {
      // Invisible text over the picture, to select and copy.
      const plain = page.getViewport({ scale: w / one.width });
      text.style.setProperty("--total-scale-factor", String(plain.scale));
      await new pdfjs.TextLayer({ textContentSource: page.streamTextContent(), container: text, viewport: plain } as ConstructorParameters<typeof pdfjs.TextLayer>[0]).render();
    }
    page.cleanup();
  };
  const tryDraw = (e: HTMLDivElement) => void draw(e).catch((err) => !signal.aborted && console.error(err));

  const seen = new IntersectionObserver(
    (list) => {
      for (const { target, isIntersecting } of list) {
        const e = target as HTMLDivElement;
        if (isIntersecting) {
          visible.add(e);
          tryDraw(e);
        } else {
          visible.delete(e);
          drawn.delete(e);
          e.replaceChildren();
        }
      }
    },
    { root: box, rootMargin: "800px 0px" },
  );
  const again = () => {
    sheets.forEach(size);
    visible.forEach(tryDraw);
  };
  const scale = (to: number) => {
    const place = at();
    zoom = Math.max(LEAST, Math.min(MOST, Math.abs(to - 1) < 0.06 ? 1 : to));
    percent.textContent = `${Math.round(zoom * 100)} %`;
    again();
    show(place);
    box.scrollLeft = (box.scrollWidth - box.clientWidth) / 2;
  };

  let wide = box.clientWidth;
  const resized = new ResizeObserver(() => {
    if (box.clientWidth === wide) return;
    const place = at();
    wide = box.clientWidth;
    again();
    show(place);
  });
  if (from) show(from);
  sheets.forEach((e) => seen.observe(e));
  resized.observe(box);

  box.addEventListener("scroll", () => document.activeElement !== field && (field.value = String(Math.floor(at()) + 1)), { signal, passive: true });
  field.addEventListener("focus", () => field.select(), { signal });
  field.addEventListener(
    "keydown",
    (e) => {
      e.stopPropagation();
      if (e.key === "Enter" && Number(field.value)) open(Number(field.value));
      if (e.key === "Enter" || e.key === "Escape") box.focus({ preventScroll: true });
    },
    { signal },
  );
  field.addEventListener("blur", () => (field.value = String(Math.floor(at()) + 1)), { signal });
  box.addEventListener(
    "wheel",
    (e) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      scale(zoom * (e.deltaY < 0 ? 1.1 : 1 / 1.1));
    },
    { signal, passive: false },
  );
  addEventListener(
    "keydown",
    (e) => {
      if (e.altKey || e.target instanceof HTMLInputElement) return;
      if (e.key === "+" || e.key === "=") scale(zoom * 1.25);
      else if (e.key === "-") scale(zoom / 1.25);
      else if (e.key === "0") scale(1);
      else return;
      e.preventDefault();
    },
    { signal },
  );
  box.focus({ preventScroll: true });
  return {
    at,
    stop() {
      end.abort();
      seen.disconnect();
      resized.disconnect();
      void loading.destroy();
    },
  };
}
