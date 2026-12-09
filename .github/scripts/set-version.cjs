// Rewrites the package version in Cargo.toml and Cargo.lock in place, so the
// build can run with --locked and the binary reports the release version.
//
//   node .github/scripts/set-version.cjs 0.1.1-nightly.20261209.42

const fs = require("node:fs");

function setManifestVersion(toml, version) {
  let inPackage = false;
  let replaced = false;
  const lines = toml.split("\n").map((line) => {
    if (/^\s*\[/.test(line)) inPackage = /^\s*\[package\]\s*$/.test(line);
    if (inPackage && !replaced && /^version\s*=/.test(line)) {
      replaced = true;
      return `version = "${version}"${line.endsWith("\r") ? "\r" : ""}`;
    }
    return line;
  });
  if (!replaced) throw new Error("Cargo.toml has no [package] version.");
  return lines.join("\n");
}

function setLockVersion(lock, name, version) {
  const pattern = new RegExp(`(\\[\\[package\\]\\]\\r?\\nname = "${name}"\\r?\\nversion = ")[^"]+(")`);
  if (!pattern.test(lock)) throw new Error(`Cargo.lock has no package named ${name}.`);
  return lock.replace(pattern, `$1${version}$2`);
}

function packageName(toml) {
  const name = /\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m.exec(toml)?.[1];
  if (!name) throw new Error("Cargo.toml has no [package] name.");
  return name;
}

if (require.main === module) {
  const version = process.argv[2];
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version ?? "")) {
    console.error(`Usage: set-version.cjs <version>, got: ${version}`);
    process.exit(1);
  }
  const toml = fs.readFileSync("Cargo.toml", "utf8");
  fs.writeFileSync("Cargo.toml", setManifestVersion(toml, version));
  const lock = fs.readFileSync("Cargo.lock", "utf8");
  fs.writeFileSync("Cargo.lock", setLockVersion(lock, packageName(toml), version));
  console.log(`Version set to ${version}.`);
}

module.exports = { packageName, setLockVersion, setManifestVersion };
