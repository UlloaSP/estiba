// Writes the manifest winget needs for one release of Estiba: three files that
// name the two installers of that release and their checksums.
//
//   node .github/scripts/winget-manifest.cjs 0.2.0 release-assets/SHA256SUMS out
//
// The files land in out/manifests/u/UlloaSP/Estiba/0.2.0, which is where they
// go in https://github.com/microsoft/winget-pkgs. Nothing here submits them.

const PACKAGE = "UlloaSP.Estiba";
const REPOSITORY = "UlloaSP/estiba";
const MANIFEST_VERSION = "1.6.0";
// What installer/estiba.iss registers under: its AppId with Inno Setup's suffix.
const PRODUCT_CODE = "{B1CDA531-1204-4002-A4AE-6201FC284174}_is1";
const ARCHITECTURES = ["x64", "arm64"];

/** The SHA-256 of each file in a `sha256sum` listing, by file name. */
function checksums(listing) {
  const sums = new Map();
  for (const line of listing.split(/\r?\n/)) {
    const match = /^([0-9a-fA-F]{64}) [ *](.+)$/.exec(line.trim());
    if (match) sums.set(match[2], match[1].toUpperCase());
  }
  return sums;
}

function setupName(version, architecture) {
  return `estiba-${version}-windows-${architecture}-setup.exe`;
}

/** The three files, by name. Throws when the listing lacks an installer. */
function manifests({ version, listing }) {
  const sums = checksums(listing);
  const head = (kind) =>
    `# yaml-language-server: $schema=https://aka.ms/winget-manifest.${kind}.${MANIFEST_VERSION}.schema.json\n\n` +
    `PackageIdentifier: ${PACKAGE}\nPackageVersion: ${version}\n`;
  const tail = (type) => `ManifestType: ${type}\nManifestVersion: ${MANIFEST_VERSION}\n`;

  const installers = ARCHITECTURES.map((architecture) => {
    const name = setupName(version, architecture);
    const sum = sums.get(name);
    if (!sum) throw new Error(`There is no checksum for ${name}.`);
    return (
      `- Architecture: ${architecture}\n` +
      `  InstallerUrl: https://github.com/${REPOSITORY}/releases/download/v${version}/${name}\n` +
      `  InstallerSha256: ${sum}\n`
    );
  }).join("");

  return {
    [`${PACKAGE}.yaml`]: head("version") + "DefaultLocale: en-US\n" + tail("version"),
    [`${PACKAGE}.installer.yaml`]:
      head("installer") +
      "InstallerType: inno\n" +
      "Scope: user\n" +
      "InstallModes:\n- interactive\n- silent\n- silentWithProgress\n" +
      "UpgradeBehavior: install\n" +
      `ProductCode: '${PRODUCT_CODE}'\n` +
      `Installers:\n${installers}` +
      tail("installer"),
    [`${PACKAGE}.locale.en-US.yaml`]:
      head("defaultLocale") +
      "PackageLocale: en-US\n" +
      "Publisher: Pablo Ulloa\n" +
      "PublisherUrl: https://github.com/UlloaSP\n" +
      `PublisherSupportUrl: https://github.com/${REPOSITORY}/issues\n` +
      "PackageName: Estiba\n" +
      `PackageUrl: https://github.com/${REPOSITORY}\n` +
      "License: MIT\n" +
      `LicenseUrl: https://github.com/${REPOSITORY}/blob/v${version}/LICENSE\n` +
      "ShortDescription: A file explorer that also shows what fills a disk and clears it out.\n" +
      "Moniker: estiba\n" +
      "Tags:\n- disk-usage\n- file-explorer\n- file-manager\n- treemap\n" +
      `ReleaseNotesUrl: https://github.com/${REPOSITORY}/releases/tag/v${version}\n` +
      tail("defaultLocale"),
  };
}

/** Where the files of `version` go, inside winget-pkgs. */
function folder(version) {
  const [publisher, name] = PACKAGE.split(".");
  return ["manifests", publisher[0].toLowerCase(), publisher, name, version].join("/");
}

module.exports = { checksums, folder, manifests, setupName };

if (require.main === module) {
  const fs = require("node:fs");
  const path = require("node:path");
  const [version, listingFile, out] = process.argv.slice(2);
  if (!version || !listingFile || !out) {
    console.error("Usage: winget-manifest.cjs <version> <SHA256SUMS> <output folder>");
    process.exit(2);
  }
  const files = manifests({ version, listing: fs.readFileSync(listingFile, "utf8") });
  const target = path.join(out, folder(version));
  fs.mkdirSync(target, { recursive: true });
  for (const [name, text] of Object.entries(files)) {
    fs.writeFileSync(path.join(target, name), text);
    console.log(path.join(target, name));
  }
}
