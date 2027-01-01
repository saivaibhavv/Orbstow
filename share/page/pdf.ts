import * as pdfjs from "pdfjs-dist";
import worker from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { h } from "./dom";

pdfjs.GlobalWorkerOptions.workerSrc = worker;

/** Shows a PDF page by page. Only what is on the screen is loaded and drawn. */
export async function showPdf(url: string, into: HTMLElement): Promise<() => void> {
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
  const box = h("div", { class: "pages", tabindex: 0, role: "document", "aria-label": `${doc.numPages} pages` });
  into.replaceChildren(box);
  const first = (await doc.getPage(1)).getViewport({ scale: 1 });
  const width = () => Math.min(box.clientWidth - 24, 980);
  const sheets = Array.from({ length: doc.numPages }, (_, i) => {
    const e = h("div", { class: "page", "aria-label": `Page ${i + 1}` });
    e.dataset.ratio = String(first.height / first.width);
    box.append(e);
    return e;
  });
  const size = (e: HTMLElement) => {
    e.style.width = `${width()}px`;
    e.style.height = `${width() * Number(e.dataset.ratio)}px`;
  };
  sheets.forEach(size);
  const drawn = new Map<HTMLElement, number>();
  const visible = new Set<HTMLDivElement>();

  const draw = async (e: HTMLDivElement) => {
    const w = width();
    if (drawn.get(e) === w) return;
    drawn.set(e, w);
    const page = await doc.getPage(sheets.indexOf(e) + 1);
    const one = page.getViewport({ scale: 1 });
    e.dataset.ratio = String(one.height / one.width);
    size(e);
    const scale = (w / one.width) * Math.min(2, devicePixelRatio);
    const viewport = page.getViewport({ scale });
    const canvas = h("canvas", { width: Math.floor(viewport.width), height: Math.floor(viewport.height) });
    await page.render({ canvas, viewport }).promise;
    // Scrolled away or resized meanwhile.
    if (drawn.get(e) === w) e.replaceChildren(canvas);
    page.cleanup();
  };
  const seen = new IntersectionObserver(
    (list) => {
      for (const { target, isIntersecting } of list) {
        const e = target as HTMLDivElement;
        if (isIntersecting) {
          visible.add(e);
          draw(e).catch((err) => console.error(err));
        } else {
          visible.delete(e);
          drawn.delete(e);
          e.replaceChildren();
        }
      }
    },
    { root: box, rootMargin: "800px 0px" },
  );
  sheets.forEach((e) => seen.observe(e));
  const resized = new ResizeObserver(() => {
    sheets.forEach(size);
    visible.forEach((e) => void draw(e).catch((err) => console.error(err)));
  });
  resized.observe(box);
  box.focus({ preventScroll: true });
  return () => {
    seen.disconnect();
    resized.disconnect();
    void loading.destroy();
  };
}
