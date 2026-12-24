// Writes THIRD-PARTY-LICENSES.txt, which goes into the packages. Run it after changing a dependency.
import { execSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const run = (command) => execSync(command, { encoding: "utf8", maxBuffer: 1 << 28 });
const texts = (folder) =>
  readdirSync(folder, { withFileTypes: true })
    .filter((f) => f.isFile() && /^(licen[cs]e|copying|notice|unlicense)/i.test(f.name))
    .map((f) => readFileSync(join(folder, f.name), "utf8").replace(/\r\n/g, "\n").trim())
    .sort();

const crates = JSON.parse(run("cargo metadata --format-version 1 --locked --manifest-path src-tauri/Cargo.toml"))
  .packages.filter((p) => p.name !== "postilla")
  .map((p) => ({ name: p.name, version: p.version, license: p.license, source: p.repository, authors: p.authors, folder: dirname(p.manifest_path) }));
const modules = run("npm ls --omit=dev --all --parseable")
  .trim()
  .split(/\r?\n/)
  .slice(1)
  .map((folder) => {
    const p = JSON.parse(readFileSync(join(folder, "package.json"), "utf8"));
    return { name: p.name, version: p.version, license: p.license, source: p.repository?.url ?? p.repository, folder };
  });

// Many packages share a text word for word: it is written once, after their names.
const shared = new Map();
const lines = [];
for (const p of [...crates, ...modules].sort((a, b) => a.name.localeCompare(b.name, "en") || a.version.localeCompare(b.version))) {
  const name = `${p.name} ${p.version}`;
  lines.push(`${name}: ${p.license ?? "see its text"}${p.source ? `, ${p.source}` : ""}`);
  const own = texts(p.folder);
  for (const text of own) shared.set(text, [...(shared.get(text) ?? []), name]);
  // Without a text of its own, the standard one below counts for it.
  if (!own.length && p.authors?.length) lines.push(`  Copyright: ${p.authors.join(", ")}`);
}
const rule = "-".repeat(78);
const standard = {
  MIT: `Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the
following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial
portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`,
  "BSD-3-Clause": `Redistribution and use in source and binary forms, with or without modification, are permitted
provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and
the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and
the following disclaimer in the documentation and/or other materials provided with the distribution.
3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or
promote products derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED
WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR
TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF
ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`,
};
for (const [name, text] of Object.entries(standard)) shared.set(`${name} License\n\n${text}`, [`Standard text of ${name}`]);
const body = [...shared].map(([text, names]) => `${rule}\n${names.join(", ")}\n${rule}\n\n${text}`);
writeFileSync(
  "THIRD-PARTY-LICENSES.txt",
  `Postilla contains the software and fonts listed below, each under its own licence.
The source of every package, the ones under MPL-2.0 included, is at the address next to its name,
on https://crates.io or on https://www.npmjs.com.

${lines.join("\n")}

${body.join("\n\n")}
`,
);
console.log(`${crates.length} crates, ${modules.length} npm packages`);
