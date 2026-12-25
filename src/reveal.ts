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
