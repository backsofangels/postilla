import "pdfjs-dist/legacy/web/pdf_viewer.css";
// The viewer reads the library from a global, so this import must stay first.
import { AnnotationMode, getDocument, GlobalWorkerOptions, type PDFDocumentLoadingTask } from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import { EventBus, PDFLinkService, PDFViewer } from "pdfjs-dist/legacy/web/pdf_viewer.mjs";
import { language, t } from "./i18n";
import { onPage, onPdf, pickPoint, type Place, scrollBy, zoomStep } from "./reveal";

GlobalWorkerOptions.workerSrc = workerUrl;

/** The viewer's own translations are English only. The one it needs, the page name, is set below. */
const silent = {
  getLanguage: () => language,
  getDirection: () => "ltr",
  get: async () => "",
  translate: async () => {},
  translateOnce: async () => {},
  destroy: async () => {},
  pause: () => {},
  resume: () => {},
};

/** A point of the PDF, measured like a `Place`. */
export interface Point {
  page: number;
  x: number;
  y: number;
}

/** Shows a PDF as wide as `container` or zoomed, and keeps the position when a new one arrives. */
export class PdfView {
  #viewer: PDFViewer;
  #links: PDFLinkService;
  #task: PDFDocumentLoadingTask | undefined;
  #position = { top: 0, left: 0 };
  /** The scale chosen by the user. Without one the pages are as wide as the view. */
  #zoom: number | undefined;
  /** The box around the place in view. */
  #mark: { place: Place; box: HTMLDivElement; fade: Animation } | undefined;

  constructor(
    private container: HTMLDivElement,
    private picked: (point: Point) => void,
    private scaled: () => void,
  ) {
    container.addEventListener("dblclick", ({ target, clientX, clientY }) => {
      // A link has its own action.
      if (target instanceof Element && !target.closest("a")) this.#pick(target, clientX, clientY);
    });
    // Acts on release: a key still held would repeat into the editor and replace the selected line.
    let armed = false;
    container.addEventListener("keydown", ({ key, target, repeat, ctrlKey, shiftKey, altKey, metaKey }) => {
      if (key === "Enter" && !repeat) armed = target === container && !(ctrlKey || shiftKey || altKey || metaKey);
    });
    container.addEventListener("blur", () => (armed = false));
    container.addEventListener("keyup", ({ key }) => {
      if (key !== "Enter" || !armed) return;
      armed = false;
      const { left, top } = container.getBoundingClientRect();
      const pages = [...container.querySelectorAll(".page")];
      // One third from the left: the middle of a two column page is the gap between them.
      const point = pickPoint(
        { left, top, width: container.clientWidth, height: container.clientHeight },
        pages.map((page) => page.getBoundingClientRect()),
      );
      if (point) this.#pick(pages[point.index], point.x, point.y);
    });
    const eventBus = new EventBus();
    // A link of the article must not change the zoom chosen by the user.
    this.#links = new PDFLinkService({ eventBus, ignoreDestinationZoom: true });
    // An external link would replace the whole app with a web page.
    this.#links.externalLinkEnabled = false;
    this.#viewer = new PDFViewer({
      container,
      eventBus,
      linkService: this.#links,
      annotationMode: AnnotationMode.ENABLE,
      removePageBorders: true,
      l10n: silent as never,
    });
    this.#links.setViewer(this.#viewer);
    eventBus.on("pagesinit", () => {
      this.#viewer.currentScaleValue = String(this.#zoom ?? "page-width");
      container.scrollTo(this.#position);
      container.querySelectorAll(".page").forEach((page, index) => {
        page.ariaLabel = t("pdf.page", { n: String(index + 1) });
      });
    });
    eventBus.on("scalechanging", () => this.scaled());
    // PDF.js removes from a page what it does not know when it draws the page again.
    eventBus.on("pagerender", ({ pageNumber }: { pageNumber: number }) => this.#place(pageNumber));
    eventBus.on("pagerendered", ({ pageNumber }: { pageNumber: number }) => this.#place(pageNumber));
    let width = container.clientWidth;
    new ResizeObserver(() => {
      // The height also changes when errors appear, but it does not affect the scale.
      if (container.clientWidth === width) return;
      width = container.clientWidth;
      if (!this.#task || !width) return;
      if (this.#zoom === undefined) this.#viewer.currentScaleValue = "page-width";
      // The lower limit depends on the width.
      else this.scaled();
    }).observe(container);
  }

  #pick(target: Element | null, clientX: number, clientY: number) {
    const div = target?.closest<HTMLElement>(".page");
    if (!div) return;
    const page = Number(div.dataset.pageNumber);
    const view = this.#viewer.getPageView(page - 1);
    if (!view) return;
    const rect = div.getBoundingClientRect();
    const left = (clientX - rect.left) / rect.width;
    const top = (clientY - rect.top) / rect.height;
    this.picked({ page, ...onPdf(left, top, view.viewport) });
  }

  /** Undefined until the first page is there. */
  get zoom() {
    const page = this.#task && this.#viewer.getPageView(0);
    if (!page) return;
    const scale = this.#viewer.currentScale;
    // The same formula that PDF.js uses for "page-width" without page borders.
    const fit = (this.container.clientWidth / page.width) * page.scale;
    return {
      percent: Math.round(scale * 100),
      canZoomOut: scale - zoomStep(scale, -1, fit) > 1e-6,
      canZoomIn: zoomStep(scale, 1, fit) - scale > 1e-6,
      fit,
    };
  }

  /** One step closer or farther. False at a limit. */
  zoomBy(direction: 1 | -1) {
    const zoom = this.zoom;
    if (!zoom || !(direction > 0 ? zoom.canZoomIn : zoom.canZoomOut)) return false;
    this.#zoom = zoomStep(this.#viewer.currentScale, direction, zoom.fit);
    this.#viewer.currentScale = this.#zoom;
    return true;
  }

  /** Back to pages as wide as the view. */
  fit() {
    this.#zoom = undefined;
    if (this.#task) this.#viewer.currentScaleValue = "page-width";
  }

  async show(data: ArrayBuffer) {
    // shortcut: no cmaps and no wasm decoders, add them if figures with JPEG 2000 or Asian fonts look wrong.
    const task = getDocument({ data });
    const pdf = await task.promise;
    this.#position = { top: this.container.scrollTop, left: this.container.scrollLeft };
    const old = this.#task;
    this.#task = task;
    this.unmark();
    this.#viewer.setDocument(pdf);
    this.#links.setDocument(pdf);
    await old?.destroy();
  }

  /** Puts a box around `place` for a moment and brings it to the middle. False if there is no such page. */
  reveal(place: Place) {
    this.unmark();
    const page = this.#task && this.#viewer.getPageView(place.page - 1);
    if (!page) return false;
    const box = document.createElement("div");
    box.className = "pdf-mark";
    box.ariaHidden = "true";
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    // An animation of its own, so that it goes on from where it was when the box is put back.
    const fade = box.animate([{ opacity: 1 }, { opacity: 1, offset: still ? 1 : 0.8 }, { opacity: still ? 1 : 0 }], {
      duration: still ? 2000 : 2500,
      fill: "forwards",
    });
    this.#mark = { place, box, fade };
    fade.onfinish = () => this.unmark();
    this.#place(place.page);
    const view = this.container.getBoundingClientRect();
    const rect = box.getBoundingClientRect();
    this.container.scrollTop += scrollBy(rect.top - view.top, rect.height, this.container.clientHeight);
    this.container.scrollLeft += scrollBy(rect.left - view.left, rect.width, this.container.clientWidth);
    return true;
  }

  #place(number: number) {
    if (this.#mark?.place.page !== number) return;
    const { place, box } = this.#mark;
    const page = this.#viewer.getPageView(number - 1)!;
    for (const [side, value] of Object.entries(onPage(place, page.viewport))) box.style.setProperty(side, `${value}%`);
    if (box.parentElement !== page.div) page.div.append(box);
  }

  unmark() {
    this.#mark?.box.remove();
    this.#mark?.fade.cancel();
    this.#mark = undefined;
  }

  clear() {
    this.unmark();
    this.#viewer.setDocument(null as never);
    this.#links.setDocument(null);
    this.#task?.destroy();
    this.#task = undefined;
    this.container.scrollTo(0, 0);
  }
}
