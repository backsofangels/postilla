import { expect, test } from "vitest";
import { onPage, onPdf, pickPoint, scrollBy, type Viewport, zoomStep } from "./reveal";

const place = { page: 1, x: 10, y: 20, width: 50, height: 10 };

/** From the middle of the box as shown back to the middle of the place. */
function expectCentre(viewport: Viewport) {
  const { left, top, width, height } = onPage(place, viewport);
  const point = onPdf((left + width / 2) / 100, (top + height / 2) / 100, viewport);
  expect(point.x).toBeCloseTo(35);
  expect(point.y).toBeCloseTo(25);
}

test("the box is measured from the top left of the page box", () => {
  // A page box of 100 by 200 points that does not start at zero, shown twice as large.
  const viewport: Viewport = {
    viewBox: [5, 7, 105, 207],
    width: 200,
    height: 400,
    convertToViewportPoint: (x, y) => [(x - 5) * 2, (207 - y) * 2],
    convertToPdfPoint: (x, y) => [x / 2 + 5, 207 - y / 2],
  };
  expect(onPage(place, viewport)).toEqual({ left: 10, top: 10, width: 50, height: 5 });
  expectCentre(viewport);
});

test("on a rotated page width and height change places", () => {
  // Turned by 90 degrees: the page of 100 by 200 is shown 200 wide.
  const viewport: Viewport = {
    viewBox: [0, 0, 100, 200],
    width: 200,
    height: 100,
    convertToViewportPoint: (x, y) => [y, x],
    convertToPdfPoint: (x, y) => [y, x],
  };
  expect(onPage(place, viewport)).toEqual({ left: 85, top: 10, width: 5, height: 50 });
  expectCentre(viewport);
});

test("the box goes to the middle of the view, or to its top if it does not fit", () => {
  expect(scrollBy(500, 20, 400)).toBe(310);
  expect(scrollBy(500, 600, 400)).toBe(484);
});

test("zoom steps stop at the limits and never go the wrong way", () => {
  expect(zoomStep(1, 1, 1)).toBe(1.25);
  expect(zoomStep(3.9, 1, 1)).toBe(4);
  expect(zoomStep(5, 1, 5)).toBe(5);
  expect(zoomStep(0.3, -1, 1)).toBe(0.25);
  expect(zoomStep(0.25, -1, 0.2)).toBe(0.2);
});

test("Enter picks a point in the visible part of a page", () => {
  const view = { left: 0, top: 0, width: 300, height: 600 };
  // Narrower than the view and centred.
  expect(pickPoint(view, [{ left: 90, top: 0, width: 120, height: 600 }])).toEqual({ index: 0, x: 130, y: 300 });
  // Scrolled sideways.
  expect(pickPoint(view, [{ left: -600, top: 0, width: 900, height: 600 }])).toEqual({ index: 0, x: 100, y: 300 });
  // The middle falls between two pages: the nearer one.
  const pages = [
    { left: 0, top: 0, width: 300, height: 280 },
    { left: 0, top: 310, width: 300, height: 280 },
  ];
  expect(pickPoint(view, pages)).toEqual({ index: 1, x: 100, y: 310 });
  expect(pickPoint(view, [{ left: 0, top: 900, width: 300, height: 100 }])).toBeUndefined();
});
