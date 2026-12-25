import { expect, test } from "vitest";
import { inviteProblem, outcome } from "./invite";
import { shareProblem, suggestedName } from "./share";
import { reason } from "./sync";

test("suggests a name that the services accept", () => {
  const names = {
    "Università è qui": "Universita-e-qui",
    "tesi (finale) 2": "tesi-finale-2",
    "_bozza.git": "bozza",
    "a.b_c-d": "a.b_c-d",
    "论文": "",
    ["x".repeat(99) + "-y"]: "x".repeat(99),
  };
  for (const [folder, name] of Object.entries(names)) expect(suggestedName(folder), folder).toBe(name);
});

test("every error has a sentence and a place for the focus", () => {
  expect(shareProblem({ too_heavy: "dati.csv" }, false)).toEqual({ key: "share.tooHeavy", focus: "share-where", file: "dati.csv" });
  expect(shareProblem({ too_heavy: "dati.csv" }, true).focus).toBe("share-address");
  expect(shareProblem("no_access", false).key).toBe("share.notAllowed");
  expect(shareProblem("no_access", true)).toEqual({ key: "share.noAccess", focus: "share-address" });
  expect(shareProblem("unclear", false)).toEqual({ key: "share.unclear", focus: "share-close", hide: "all" });
  for (const other of ["service", "never seen", undefined, null, new Error("x")]) {
    expect(shareProblem(other, false)).toEqual({ key: "share.failed", focus: "share-confirm" });
  }
  expect(inviteProblem("not_owner")).toBe("invite.notOwner");
  expect(inviteProblem("never seen")).toBe("invite.failed");
  expect(reason("unclear", "GitHub")).not.toBe(reason("io", "GitHub"));
  expect(reason("too_many", "GitHub")).toContain("GitHub");
});

test("chooses the message for the colleague", () => {
  expect(outcome("invited", true, false).letter).toBe("invite.messageUser");
  expect(outcome("invited", false, true)).toEqual({ status: ["invite.invited"], letter: "invite.messageEmail" });
  expect(outcome("added", false, false).letter).toBe("invite.messageAdded");
  expect(outcome("already", false, true).letter).toBe("invite.messageEmail");
  expect(outcome("already", true, false).letter).toBe("invite.messageAdded");
});
