import { expect, test } from "vitest";
import { problemOf } from "./shared";

test("every error has a sentence and a place for the focus", () => {
  const web = "https://github.com/anna/a";
  expect(problemOf("no_access", web)).toEqual(["shared.noAccess", "shared-address"]);
  expect(problemOf("no_access", "git@github.com:anna/a.git")).toEqual(["shared.noAccessKey", "shared-address"]);
  const github = { server: "https://github.com" };
  expect(problemOf("no_access", web, github)).toEqual(["shared.needsAccount", "shared-access"]);
  expect(problemOf("no_access", web, { ...github, user: "anna" })).toEqual(["shared.wrongAccount", "shared-access"]);
  expect(problemOf("sign_in_again", web, github)).toEqual(["error.sign_in_again", "shared-access"]);
  expect(problemOf("exists", web)).toEqual(["shared.exists", "shared-name"]);
  expect(problemOf("missing", web)).toEqual(["shared.notWritten", "shared-choose"]);
  expect(problemOf("no_counterpart", web)).toEqual(["shared.noMain", "shared-close"]);
  expect(problemOf("unsafe_settings", web)).toEqual(["shared.unsafe", "shared-choose"]);
  expect(problemOf("old_git", web)).toEqual(["shared.oldGit", "shared-close"]);
  expect(problemOf("broken_git", web)).toEqual(["error.broken_git", "shared-close"]);
  for (const other of ["git_refused", "never seen", undefined, new Error("x")]) {
    expect(problemOf(other, web)).toEqual(["shared.failed", "shared-confirm"]);
  }
});
