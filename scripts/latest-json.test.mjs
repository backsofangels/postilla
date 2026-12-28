import { expect, test } from "vitest";
import { manifest } from "./latest-json.mjs";

const encode = (text) => Buffer.from(text).toString("base64");
const line = (id) => encode(`Ed${id}${"x".repeat(32)}`);
const pubkey = (id) => encode(`untrusted comment: key\n${line(id)}\n`);
const signature = (id, version) =>
  encode(`untrusted comment: s\n${line(id)}\ntrusted comment: timestamp:1\tfile:f\tversion:${version}\nglobal\n`);

const names = ["p-windows-x64.zip", "p-macos-universal.app.tar.gz", "p-linux-x64.deb", "p-linux-x64.AppImage"];
const signed = (id = "AAAAAAAA", version = "1.2.0-beta.1") =>
  Object.fromEntries(names.map((name) => [name, `${signature(id, version)}\n`]));
const build = (files) => manifest(files, "v1.2.0-beta.1", "me/app", pubkey("AAAAAAAA"), new Date(0));

test("lists every package for its system", () => {
  const { version, pub_date, platforms } = build(signed());
  expect([version, pub_date]).toEqual(["1.2.0-beta.1", "1970-01-01T00:00:00.000Z"]);
  expect(Object.keys(platforms)).toEqual([
    "windows-x86_64",
    "darwin-x86_64",
    "darwin-aarch64",
    "linux-x86_64-deb",
    "linux-x86_64-appimage",
  ]);
  expect(platforms["darwin-aarch64"].url).toBe(
    "https://github.com/me/app/releases/download/v1.2.0-beta.1/p-macos-universal.app.tar.gz",
  );
  expect(platforms["windows-x86_64"].signature).toBe(signature("AAAAAAAA", "1.2.0-beta.1"));
});

test("refuses what no app would accept", () => {
  const without = signed();
  delete without["p-linux-x64.deb"];
  expect(() => build(without)).toThrow("linux-x64.deb");
  expect(() => build(signed("BBBBBBBB"))).toThrow("not signed with the key");
  expect(() => build(signed("AAAAAAAA", "1.2.0"))).toThrow("not signed for version");
});
