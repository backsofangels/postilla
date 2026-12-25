import { expect, test } from "vitest";
import { needsKey, problemOf } from "./shared";

test("recognizes the addresses that need a key", () => {
  for (const address of ["git@github.com:anna/a.git", " ssh://git@host/a.git", "git clone git@host:a.git"]) {
    expect(needsKey(address), address).toBe(true);
  }
  for (const address of ["https://github.com/anna/a", "https://anna@host/a.git", "https://anna:x@host:8443/a", "C:\\a", ""]) {
    expect(needsKey(address), address).toBe(false);
  }
});

test("every error has a sentence and a place for the focus", () => {
  const web = "https://github.com/anna/a";
  expect(problemOf("no_access", web)).toEqual(["shared.noAccess", "shared-address"]);
  expect(problemOf("no_access", "git@github.com:anna/a.git")).toEqual(["shared.noAccessKey", "shared-address"]);
  expect(problemOf("exists", web)).toEqual(["shared.exists", "shared-name"]);
  expect(problemOf("missing", web)).toEqual(["shared.notWritten", "shared-choose"]);
  expect(problemOf("no_counterpart", web)).toEqual(["shared.noMain", "shared-close"]);
  expect(problemOf("unsafe_settings", web)).toEqual(["shared.unsafe", "shared-choose"]);
  expect(problemOf("old_git", web)).toEqual(["shared.oldGit", "shared-close"]);
  for (const other of ["git_refused", "never seen", undefined, new Error("x")]) {
    expect(problemOf(other, web)).toEqual(["shared.failed", "shared-confirm"]);
  }
});
