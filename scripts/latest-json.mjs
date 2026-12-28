// Writes latest.json, which the app reads to find a new version. Run by the release workflow after signing.
// Use: node scripts/latest-json.mjs <folder of packages and .sig files> <tag> <owner/repository>
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/** The keys of the manifest each package is for. */
const PLATFORMS = [
  ["-windows-x64.zip", ["windows-x86_64"]],
  // One file for both processors.
  ["-macos-universal.app.tar.gz", ["darwin-x86_64", "darwin-aarch64"]],
  // No plain `linux-x86_64`: each package is only for who installed that kind.
  ["-linux-x64.deb", ["linux-x86_64-deb"]],
  ["-linux-x64.AppImage", ["linux-x86_64-appimage"]],
];

const decode = (text) => Buffer.from(text, "base64");
/** The second line of a minisign key or signature: two bytes of algorithm, then the id of the key. */
const keyId = (text) => decode(decode(text).toString().split("\n")[1]).subarray(2, 10).toString("hex");

/**
 * `files` maps each name to the content of its `.sig`. Fails on what every installed app would refuse:
 * a package missing, another key, or a signature that does not name the version.
 */
export function manifest(files, tag, repository, pubkey, date = new Date()) {
  const version = tag.replace(/^v/, "");
  const platforms = {};
  for (const [ending, keys] of PLATFORMS) {
    const name = Object.keys(files).find((file) => file.endsWith(ending));
    if (!name) throw new Error(`No signed package ending in ${ending}`);
    const signature = files[name].trim();
    if (keyId(signature) !== keyId(pubkey)) throw new Error(`${name} is not signed with the key of tauri.conf.json`);
    const trusted = decode(signature).toString().split("\n")[2];
    if (!trusted.split("\t").includes(`version:${version}`)) throw new Error(`${name} is not signed for version ${version}`);
    const url = `https://github.com/${repository}/releases/download/${tag}/${name}`;
    for (const key of keys) platforms[key] = { url, signature };
  }
  return { version, pub_date: date.toISOString(), platforms };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [folder, tag, repository] = process.argv.slice(2);
  const files = Object.fromEntries(
    readdirSync(folder)
      .filter((name) => name.endsWith(".sig"))
      .map((name) => [name.slice(0, -4), readFileSync(join(folder, name), "utf8")]),
  );
  const config = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
  const written = manifest(files, tag, repository, config.plugins.updater.pubkey);
  writeFileSync(join(folder, "latest.json"), JSON.stringify(written, null, 2) + "\n");
}
