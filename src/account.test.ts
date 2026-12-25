import { expect, test, vi } from "vitest";
import { type Account, accessFor, signInProblem } from "./account";

const rust = vi.hoisted(() => ({ accounts: [] as unknown[], ways: undefined as unknown }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string) => {
    if (command === "accounts") return rust.accounts;
    if (rust.ways) throw rust.ways;
  },
}));

const anna: Account = { server: "https://github.com", kind: "github", user: "anna", remembered: true };

test("offers an account only where it helps", async () => {
  const web = "https://github.com/anna/a.git";
  expect(await accessFor("offline", web)).toBeUndefined();
  expect(await accessFor("no_access", "git@github.com:anna/a.git")).toBeUndefined();
  expect(await accessFor("no_access", web)).toEqual({ server: "https://github.com" });
  expect(await accessFor("sign_in_again", web)).toEqual({ server: "https://github.com" });
  rust.accounts = [anna];
  expect(await accessFor("no_access", web)).toEqual({ server: "https://github.com", user: "anna" });
  // An account that has expired is the one to use again.
  expect(await accessFor("sign_in_again", web)).toEqual({ server: "https://github.com" });
});

test("a server without accounts is not an account to ask for", async () => {
  for (const [ways, access] of [
    ["service", undefined],
    ["insecure", undefined],
    ["offline", { server: "https://git.lan" }],
    // Not approved yet: the button stays, the question comes when it is pressed.
    ["stopped", { server: "https://git.lan" }],
    [undefined, { server: "https://git.lan" }],
  ] as const) {
    rust.ways = ways;
    expect(await accessFor("no_access", "https://git.lan/a.git"), ways).toEqual(access);
  }
});

test("every failed sign-in has a sentence and a way on", () => {
  expect(signInProblem("expired", "code")).toEqual({ key: "account.expired", again: "account.newCode", calm: true });
  expect(signInProblem("service", "other")).toEqual({ key: "account.notGitlab", field: "account-host" });
  expect(signInProblem("service", "code")).toEqual({ key: "account.failed", again: "account.retry" });
  expect(signInProblem("bad_key", "key")).toEqual({ key: "account.badKey", field: "account-key" });
  expect(signInProblem("insecure", "list")).toEqual({ key: "error.insecure", field: undefined });
  for (const error of ["stopped", "never seen", undefined, { a: 1 }]) {
    expect(signInProblem(error, "other")).toEqual({ key: "account.failed", again: "account.retry" });
  }
});
