import "pdfjs-dist/legacy/web/pdf_viewer.css";
// The viewer reads the library from a global, so this import must stay first.
import { AnnotationMode, getDocument, GlobalWorkerOptions, type PDFDocumentLoadingTask } from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import { EventBus, PDFLinkService, PDFViewer } from "pdfjs-dist/legacy/web/pdf_viewer.mjs";
import { language, t } from "./i18n";
import { onPage, type Place, scrollBy } from "./reveal";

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

/** Shows a PDF as wide as `container`, and keeps the position when a new one arrives. */
export class PdfView {
  #viewer: PDFViewer;
  #links: PDFLinkService;
  #task: PDFDocumentLoadingTask | undefined;
  #position = { top: 0, left: 0 };
  /** The box around the place in view. */
  #mark: { place: Place; box: HTMLDivElement; fade: Animation } | undefined;

  constructor(private container: HTMLDivElement) {
    const eventBus = new EventBus();
    this.#links = new PDFLinkService({ eventBus });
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
      this.#viewer.currentScaleValue = "page-width";
      container.scrollTo(this.#position);
      container.querySelectorAll(".page").forEach((page, index) => {
        page.ariaLabel = t("pdf.page", { n: String(index + 1) });
      });
    });
    // PDF.js removes from a page what it does not know when it draws the page again.
    eventBus.on("pagerender", ({ pageNumber }: { pageNumber: number }) => this.#place(pageNumber));
    eventBus.on("pagerendered", ({ pageNumber }: { pageNumber: number }) => this.#place(pageNumber));
    let width = container.clientWidth;
    new ResizeObserver(() => {
      // The height also changes when errors appear, but it does not affect the scale.
      if (container.clientWidth === width) return;
      width = container.clientWidth;
      if (this.#task && width) this.#viewer.currentScaleValue = "page-width";
    }).observe(container);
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
