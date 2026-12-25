import { invoke } from "@tauri-apps/api/core";
import { placeOf } from "./address";
import { type Key, t } from "./i18n";
import { $, element, visible } from "./window";

export interface Listed {
  name: string;
  /** With its owner: it tells apart two projects with the same name. */
  path: string;
  address: string;
  updated: string;
}

interface Page {
  projects: Listed[];
  /** The page to ask for next, if there may be others. */
  next: number | null;
}

interface Owner {
  choose: (address: string) => void;
  /** The account of this server is no longer good. */
  signIn: (server: string | undefined) => void;
}

/** The pages to ask for, by server. */
type Pages = Map<string, number>;

const DELAY = 300;

/** The projects of the user on all the services, below the field that searches them. */
export class Projects {
  #list = $("shared-projects");
  #known = new Set<string>();
  #next: Pages = new Map();
  #failed: Pages = new Map();
  #timer: ReturnType<typeof setTimeout> | undefined;
  /** Grows with each request, so that a slow answer never covers a later one. */
  #request = 0;

  constructor(private owner: Owner) {
    $("shared-more").onclick = async () => {
      const first = await this.#load(this.#next);
      if (first === undefined) return;
      (first ?? ($("shared-more").hidden ? $("shared-address") : $("shared-more"))).focus();
    };
    $("shared-retry").onclick = async () => {
      if ((await this.#load(this.#failed)) !== undefined && $("shared-retry").hidden) $("shared-address").focus();
    };
  }

  get first() {
    return this.#list.querySelector("button");
  }

  hide() {
    this.#request++;
    clearTimeout(this.#timer);
    this.#known.clear();
    this.#next.clear();
    this.#failed.clear();
    this.#list.replaceChildren();
    this.#list.hidden = $("shared-more").hidden = $("shared-retry").hidden = true;
    $("shared-listing").textContent = "";
  }

  search(servers: string[], delay = DELAY) {
    this.hide();
    $("shared-listing").textContent = t("shared.loading");
    this.#timer = setTimeout(() => this.#load(new Map(servers.map((server) => [server, 1]))), delay);
  }

  /** Adds these pages to the list. Returns the first project added, or nothing if a later request took over. */
  async #load(pages: Pages) {
    const request = ++this.#request;
    const query = $<HTMLInputElement>("shared-address").value.trim();
    $("shared-listing").textContent = t("shared.loading");
    const answers = await Promise.all(
      [...pages].map(async ([server, page]) => {
        try {
          return { server, page, found: await invoke<Page>("list_projects", { server, query, page }) };
        } catch (error) {
          return { server, page, error };
        }
      }),
    );
    if (request !== this.#request) return undefined;
    let expired: string | undefined;
    const problems: string[] = [];
    const added: (Listed & { server: string })[] = [];
    for (const { server, page, found, error } of answers) {
      this.#next.delete(server);
      this.#failed.delete(server);
      if (found) {
        added.push(...found.projects.map((project) => ({ ...project, server })));
        if (found.next !== null) this.#next.set(server, found.next);
      } else if (error === "sign_in_again") {
        expired ??= server;
        problems.push(t("error.sign_in_again"));
      } else {
        this.#failed.set(server, page);
        problems.push(t("shared.listFailed", { place: placeOf(server) }));
      }
    }
    const items = newest(added, this.#known).map((project) => {
      this.#known.add(project.address);
      const button = element("button");
      button.type = "button";
      const where = t("shared.by", { path: visible(project.path), place: placeOf(project.server) });
      button.append(element("strong", visible(project.name)), element("span", where));
      button.onclick = () => this.owner.choose(project.address);
      const item = element("li");
      item.append(button);
      return item;
    });
    this.#list.append(...items);
    this.#list.hidden = !this.#known.size;
    $("shared-more").hidden = !this.#next.size;
    $("shared-retry").hidden = !this.#failed.size;
    this.owner.signIn(expired);
    const count = t(countKey(this.#known.size, this.#next.size > 0, query), { n: String(this.#known.size) });
    $("shared-listing").textContent = [...new Set(problems)].join(" ") || count;
    return items[0]?.querySelector("button") ?? null;
  }
}

/** Without the projects already in the list. The services write their dates in different ways. */
export function newest<T extends Listed>(projects: T[], known: Set<string>): T[] {
  const time = ({ updated }: Listed) => Date.parse(updated) || 0;
  const fresh = new Map(projects.filter(({ address }) => !known.has(address)).map((project) => [project.address, project]));
  return [...fresh.values()].sort((a, b) => time(b) - time(a));
}

/** Nothing so far is not nothing at all, while there are other pages. */
export function countKey(found: number, more: boolean, query: string): Key {
  if (found || more) return "shared.found";
  return query ? "shared.noMatch" : "shared.noneYet";
}
