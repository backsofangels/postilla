import { expect, test } from "vitest";
import { onPage, scrollBy, type Viewport } from "./reveal";

const place = { page: 1, x: 10, y: 20, width: 50, height: 10 };

test("the box is measured from the top left of the page box", () => {
  // A page box of 100 by 200 points that does not start at zero, shown twice as large.
  const viewport: Viewport = {
    viewBox: [5, 7, 105, 207],
    width: 200,
    height: 400,
    convertToViewportPoint: (x, y) => [(x - 5) * 2, (207 - y) * 2],
  };
  expect(onPage(place, viewport)).toEqual({ left: 10, top: 10, width: 50, height: 5 });
});

test("on a rotated page width and height change places", () => {
  // Turned by 90 degrees: the page of 100 by 200 is shown 200 wide.
  const viewport: Viewport = {
    viewBox: [0, 0, 100, 200],
    width: 200,
    height: 100,
    convertToViewportPoint: (x, y) => [y, x],
  };
  expect(onPage(place, viewport)).toEqual({ left: 85, top: 10, width: 5, height: 50 });
});

test("the box goes to the middle of the view, or to its top if it does not fit", () => {
  expect(scrollBy(500, 20, 400)).toBe(310);
  expect(scrollBy(500, 600, 400)).toBe(484);
});
