import { expect, test } from "vitest";
import { invitationPage, needsKey, placeOf, serverOf, webAddress } from "./address";

test("recognizes the addresses that need a key", () => {
  for (const address of ["git@github.com:anna/a.git", " ssh://git@host/a.git", "git clone git@host:a.git"]) {
    expect(needsKey(address), address).toBe(true);
  }
  for (const address of ["https://github.com/anna/a", "https://anna@host/a.git", "https://anna:x@host:8443/a", "C:\\a", ""]) {
    expect(needsKey(address), address).toBe(false);
  }
});

test("finds the server of a project", () => {
  const servers = {
    "https://github.com/anna/a.git": "https://github.com",
    "github.com/anna/a": "https://github.com",
    "https://www.GitHub.com/anna/a/tree/main": "https://github.com",
    "git clone git@github.com:anna/a.git": "https://github.com",
    "ssh://git@git.lan:2222/anna/a": "https://git.lan",
    "https://anna:x@git.uni.it:8443/a/b": "https://git.uni.it:8443",
    "http://192.168.1.5:3000/a": "http://192.168.1.5:3000",
  };
  for (const [address, server] of Object.entries(servers)) expect(serverOf(address), address).toBe(server);
  expect(["https://github.com", "https://gitlab.com", "http://git.lan:3000"].map(placeOf)).toEqual(["GitHub", "GitLab", "git.lan:3000"]);
});

test("writes addresses that a colleague can open", () => {
  expect(webAddress("http://git.lan/a.git")).toBe("http://git.lan/a.git");
  for (const address of ["git@github.com:anna/a.git", "ssh://git@github.com/anna/a.git", "ssh://git@github.com:22/anna/a.git"]) {
    expect(webAddress(address), address).toBe("https://github.com/anna/a.git");
    expect(invitationPage(address), address).toBe("https://github.com/anna/a/invitations");
  }
});
