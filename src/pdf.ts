import "pdfjs-dist/legacy/web/pdf_viewer.css";
// The viewer reads the library from a global, so this import must stay first.
import { AnnotationMode, getDocument, GlobalWorkerOptions, type PDFDocumentLoadingTask } from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import { EventBus, PDFLinkService, PDFViewer } from "pdfjs-dist/legacy/web/pdf_viewer.mjs";
import { language, t } from "./i18n";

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
    this.#viewer.setDocument(pdf);
    this.#links.setDocument(pdf);
    await old?.destroy();
  }

  clear() {
    this.#viewer.setDocument(null as never);
    this.#links.setDocument(null);
    this.#task?.destroy();
    this.#task = undefined;
    this.container.scrollTo(0, 0);
  }
}
