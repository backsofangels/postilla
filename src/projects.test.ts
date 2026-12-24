import { expect, test } from "vitest";
import { countKey, newest } from "./projects";

const project = (address: string, updated: string) => ({ name: address, path: address, address, updated });

test("puts the projects of all the services together, the most recent first and only once", () => {
  const all = [
    project("old", "2025-01-01T10:00:00Z"),
    project("no date", ""),
    // An hour before the next one, although it looks later.
    project("gitlab", "2026-03-01T12:30:00.000+02:00"),
    project("github", "2026-03-01T11:30:00Z"),
    project("known", "2026-04-01T11:30:00Z"),
    project("old", "2025-01-01T10:00:00Z"),
  ];
  expect(newest(all, new Set(["known"])).map(({ address }) => address)).toEqual(["github", "gitlab", "old", "no date"]);
});

test("says that there is nothing only when nothing is left to look at", () => {
  expect(countKey(0, true, "")).toBe("shared.found");
  expect(countKey(0, false, "")).toBe("shared.noneYet");
  expect(countKey(0, false, "tesi")).toBe("shared.noMatch");
});
