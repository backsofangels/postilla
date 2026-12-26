import { expect, test } from "vitest";
import { t } from "./i18n";
import { gitStatus, installLabel, missingLine, needsPrograms, type Programs, summary } from "./programs";

const programs = (git: Programs["git"]["state"], miktex: Programs["miktex"]["state"]): Programs => ({
  git: { state: git, version: null, installable: true },
  miktex: { state: miktex, installable: true },
});

test("the summary tells apart ready, unchanged and partly done", () => {
  const none = programs("missing", "missing");
  expect(summary(programs("ready", "ready"), none)).toBe("programs.allReady");
  expect(summary(none)).toBeUndefined();
  expect(summary(programs("missing", "missing"), none)).toBe("programs.unchanged");
  expect(summary(programs("ready", "missing"), none)).toBe("programs.partly");
});

test("statuses, the start screen line and the errors that open the panel", () => {
  expect(gitStatus({ state: "old", version: "2.30.0", installable: true })).toContain("2.30.0");
  expect(gitStatus({ state: "old", version: null, installable: true })).toBe(t("programs.oldUnknown"));
  expect(missingLine(programs("ready", "ready"))).toBe("");
  expect(missingLine(programs("ready", "missing"))).toBe(t("programs.startMissing", { name: "MiKTeX" }));
  expect(missingLine(programs("broken", "ready"))).toBe(t("programs.startNotReady", { name: "Git" }));
  expect(["no_git", "old_git", "broken_git", "no_engine", "io"].map(needsPrograms)).toEqual([true, true, true, true, false]);
});

test("an install button only for what is not ready and can be installed", () => {
  expect(installLabel({ state: "ready", version: null, installable: true })).toBeUndefined();
  expect(installLabel({ state: "missing", installable: false })).toBeUndefined();
  expect(installLabel({ state: "other", installable: true })).toBe("programs.install");
  expect(installLabel({ state: "old", version: null, installable: true })).toBe("programs.update");
});
