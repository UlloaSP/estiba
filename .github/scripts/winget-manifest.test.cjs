const assert = require("node:assert/strict");
const { test } = require("node:test");

const { checksums, folder, manifests } = require("./winget-manifest.cjs");

const X64 = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
const ARM64 = "0f343b0931126a20f133d67c2b018a3b5e1c4ef3a2b1c0d9e8f7a6b5c4d3e2f1";
const LISTING = [
  `${ARM64}  estiba-0.2.0-windows-arm64-setup.exe`,
  `1111111111111111111111111111111111111111111111111111111111111111  estiba-0.2.0-windows-x64.exe`,
  `${X64} *estiba-0.2.0-windows-x64-setup.exe\r`,
  "not a checksum line",
  "",
].join("\n");

test("checksums are read by file name, in upper case", () => {
  const sums = checksums(LISTING);
  assert.equal(sums.size, 3);
  assert.equal(sums.get("estiba-0.2.0-windows-x64-setup.exe"), X64.toUpperCase());
});

test("the installer file names both installers of the release", () => {
  const files = manifests({ version: "0.2.0", listing: LISTING });
  assert.deepEqual(Object.keys(files), [
    "UlloaSP.Estiba.yaml",
    "UlloaSP.Estiba.installer.yaml",
    "UlloaSP.Estiba.locale.en-US.yaml",
  ]);
  const installer = files["UlloaSP.Estiba.installer.yaml"];
  assert.ok(
    installer.includes(
      "- Architecture: x64\n" +
        "  InstallerUrl: https://github.com/UlloaSP/estiba/releases/download/v0.2.0/estiba-0.2.0-windows-x64-setup.exe\n" +
        `  InstallerSha256: ${X64.toUpperCase()}\n`,
    ),
  );
  assert.ok(installer.includes(`  InstallerSha256: ${ARM64.toUpperCase()}\n`));
  // The plain exe is in the listing too and is not an installer.
  assert.ok(!installer.includes("1111111111"));
  for (const text of Object.values(files)) {
    assert.ok(text.includes("PackageIdentifier: UlloaSP.Estiba\nPackageVersion: 0.2.0\n"));
    assert.ok(text.endsWith("ManifestVersion: 1.6.0\n"));
  }
});

test("a release without one of the installers has no manifest", () => {
  const listing = LISTING.split("\n")
    .filter((line) => !line.includes("arm64"))
    .join("\n");
  assert.throws(() => manifests({ version: "0.2.0", listing }), /arm64-setup\.exe/);
});

test("the files go where winget-pkgs keeps them", () => {
  assert.equal(folder("0.2.0"), "manifests/u/UlloaSP/Estiba/0.2.0");
});
