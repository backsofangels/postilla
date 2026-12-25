/** A place in the PDF, as Rust gives it: PDF points from the top left corner of the unrotated page. */
export interface Place {
  page: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The part of a PDF.js viewport that is needed here. */
export interface Viewport {
  viewBox: number[];
  width: number;
  height: number;
  convertToViewportPoint(x: number, y: number): number[];
  convertToPdfPoint(x: number, y: number): number[];
}

/** The inverse of `onPage` for one point, given as fractions of the page as shown. */
export function onPdf(left: number, top: number, viewport: Viewport) {
  const [x0, , , y1] = viewport.viewBox;
  const [x, y] = viewport.convertToPdfPoint(left * viewport.width, top * viewport.height);
  return { x: x - x0, y: y1 - y };
}

/** Where `place` is on the page as shown, in percentages of the page. */
export function onPage({ x, y, width, height }: Place, viewport: Viewport) {
  const [left, , , top] = viewport.viewBox;
  // Two opposite corners: on a rotated page width and height change places.
  const [x1, y1] = viewport.convertToViewportPoint(left + x, top - y);
  const [x2, y2] = viewport.convertToViewportPoint(left + x + width, top - y - height);
  return {
    left: (Math.min(x1, x2) / viewport.width) * 100,
    top: (Math.min(y1, y2) / viewport.height) * 100,
    width: (Math.abs(x2 - x1) / viewport.width) * 100,
    height: (Math.abs(y2 - y1) / viewport.height) * 100,
  };
}

/** How far to scroll so that a box, `top` pixels under the top of the view, ends in the middle of it. */
export function scrollBy(top: number, height: number, view: number) {
  return height > view ? top - 16 : top + height / 2 - view / 2;
}

/** The next zoom step, between 25% (or the fit scale, if smaller) and 400%. It never goes the wrong way. */
export function zoomStep(scale: number, direction: 1 | -1, fit: number) {
  return direction > 0
    ? Math.max(scale, Math.min(4, scale * 1.25))
    : Math.min(scale, Math.max(Math.min(0.25, fit), scale / 1.25));
}

export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** The point that Enter picks: on the visible page nearest to the middle, one third into its visible part. */
export function pickPoint(view: Box, pages: Box[]) {
  const middle = view.top + view.height / 2;
  let best: { index: number; x: number; y: number; far: number } | undefined;
  pages.forEach((page, index) => {
    const left = Math.max(page.left, view.left);
    const right = Math.min(page.left + page.width, view.left + view.width);
    const top = Math.max(page.top, view.top);
    const bottom = Math.min(page.top + page.height, view.top + view.height);
    if (right <= left || bottom <= top) return;
    const y = Math.min(Math.max(middle, top), bottom);
    const far = Math.abs(y - middle);
    if (!best || far < best.far) best = { index, x: left + (right - left) / 3, y, far };
  });
  return best && { index: best.index, x: best.x, y: best.y };
}
