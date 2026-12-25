import { visible } from "./window";

/** Addresses that work only with a key prepared on the computer, even inside a copied command. */
export const needsKey = (address: string) => /^(ssh:\/\/|[^\s\/:]+@[^\s:]+:)/i.test(bare(address));

const bare = (address: string) => address.trim().replace(/^git\s+clone\s+/i, "");

export const GITHUB = "https://github.com";
export const GITLAB = "https://gitlab.com";

/** The server of a project, written as in the list of the accounts: `https://github.com`. */
export function serverOf(address: string) {
  const [, scheme = "", login] = /^(?:(\w+):\/\/)?([^\/?#]*)/.exec(bare(address))!;
  let host = login.slice(login.lastIndexOf("@") + 1).toLowerCase();
  // There the number is not for the web.
  if (needsKey(address)) host = host.split(":")[0];
  if (host === "www.github.com") host = "github.com";
  return `${/^http$/i.test(scheme) ? "http" : "https"}://${host}`;
}

/** The name people know. */
export function placeOf(server: string) {
  if (server === GITHUB) return "GitHub";
  if (server === GITLAB) return "GitLab";
  return visible(server.replace(/^\w+:\/\//, ""));
}

/** The address for the browser, and for those who have no key: on a server with accounts it is the same project. */
export const webAddress = (address: string) =>
  needsKey(address)
    ? bare(address).replace(/^(?:ssh:\/\/)?(?:[^@\/]*@)?[^:\/]+(?::\d+(?=\/)|:)?\/?/i, `${serverOf(address)}/`)
    : address;

/** The page where a GitHub invitation waits for an answer. */
export const invitationPage = (address: string) => `${webAddress(address).replace(/\.git$/, "")}/invitations`;
