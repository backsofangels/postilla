import { expect, test, vi } from "vitest";
import { withAuthor } from "./author";

let folderAuthor: { name: string; email: string } | null = null;
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => folderAuthor }));
const fields: Record<string, { value: string; [key: string]: unknown }> = {};
const shown: string[] = [];
vi.mock("./window", () => ({ $: (id: string) => (fields[id] ??= { value: "", showModal, close }) }));
function showModal() {
  shown.push(fields["author-name"].value);
  queueMicrotask(() => {
    fields["author-name"].value ||= "Anna";
    fields["author-email"].value ||= "anna@example.org";
    (fields["author-form"].onsubmit as (event: object) => void)({ preventDefault() {} });
  });
}
function close() {
  (fields.author.onclose as () => void)();
}

test("asks again in another project, with the last answer only filled in", async () => {
  vi.stubGlobal("document", { body: { inert: false } });
  const work = vi.fn(async (author: unknown) => {
    if (!author) throw "no_author";
  });
  await withAuthor(work);
  await withAuthor(work);
  expect(shown).toEqual(["", "Anna"]);
  // The identity the folder already has wins over the answer given for another one.
  folderAuthor = { name: "Marco", email: "marco@example.org" };
  await withAuthor(work);
  expect(shown).toEqual(["", "Anna", "Marco"]);
  vi.unstubAllGlobals();
});
