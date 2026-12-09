const assert = require("node:assert/strict");
const { test } = require("node:test");

const {
  latestNightly,
  manifestVersionFromToml,
  nextVersion,
  prereleaseMeta,
  previousTag,
  resolve,
  stableMeta,
} = require("./release-meta.cjs");

test("the first nightly previews the manifest version", () => {
  assert.equal(nextVersion({ manifestVersion: "0.1.0", tags: [] }), "0.1.0");
});

test("once the manifest version has shipped, nightlies preview the next patch", () => {
  assert.equal(nextVersion({ manifestVersion: "0.1.0", tags: ["v0.1.0"] }), "0.1.1");
});

test("a stable tag newer than the manifest wins", () => {
  const tags = ["v0.1.0", "v0.2.3", "v0.2.3-nightly.20261209.4"];
  assert.equal(nextVersion({ manifestVersion: "0.1.0", tags }), "0.2.4");
});

test("a manifest ahead of every stable tag is kept", () => {
  assert.equal(nextVersion({ manifestVersion: "1.0.0", tags: ["v0.9.4"] }), "1.0.0");
});

test("nightly metadata", () => {
  const meta = prereleaseMeta({
    channel: "nightly",
    manifestVersion: "0.1.0",
    tags: ["v0.1.0"],
    date: new Date("2026-12-09T23:59:00Z"),
    runNumber: 42,
    sha: "0123456789abcdef0123456789abcdef01234567",
  });
  assert.deepEqual(meta, {
    channel: "nightly",
    version: "0.1.1-nightly.20261209.42",
    tag: "v0.1.1-nightly.20261209.42",
    name: "Estiba Nightly 0.1.1-nightly.20261209.42 (0123456789ab)",
    prerelease: true,
    draft: false,
    makeLatest: false,
  });
});

test("preview releases stay drafts", () => {
  const meta = prereleaseMeta({
    channel: "preview",
    manifestVersion: "0.1.0",
    tags: [],
    date: new Date("2026-01-02T00:00:00Z"),
    runNumber: 7,
    sha: "abcdefabcdefabcdef",
  });
  assert.equal(meta.version, "0.1.0-preview.20260102.7");
  assert.equal(meta.draft, true);
});

test("stable metadata", () => {
  assert.deepEqual(stableMeta({ rawVersion: "v1.2.3" }), {
    channel: "stable",
    version: "1.2.3",
    tag: "v1.2.3",
    name: "Estiba v1.2.3",
    prerelease: false,
    draft: false,
    makeLatest: true,
  });
  assert.equal(stableMeta({ rawVersion: "1.2.3-rc.1" }).makeLatest, false);
  assert.throws(() => stableMeta({ rawVersion: "banana" }));
});

test("previous tag is the newest of the same kind", () => {
  const tags = ["v0.1.1-nightly.20261209.5", "v0.1.1-nightly.20261208.4", "v0.1.0"];
  assert.equal(
    previousTag({ channel: "nightly", tags, currentTag: "v0.1.1-nightly.20261210.6" }),
    "v0.1.1-nightly.20261209.5",
  );
  assert.equal(previousTag({ channel: "stable", tags, currentTag: "v0.1.1" }), "v0.1.0");
  assert.equal(previousTag({ channel: "stable", tags: [], currentTag: "v0.1.0" }), "");
});

test("latest nightly goes by publication time", () => {
  const releases = [
    { tag_name: "v0.1.0", published_at: "2026-12-09T10:00:00Z" },
    { tag_name: "v0.1.1-nightly.20261208.4", published_at: "2026-12-08T10:00:00Z" },
    { tag_name: "v0.1.1-nightly.20261209.5", published_at: "2026-12-09T09:00:00Z" },
  ];
  assert.equal(latestNightly(releases).tag_name, "v0.1.1-nightly.20261209.5");
  assert.equal(latestNightly([]), undefined);
});

test("reads the package version from Cargo.toml", () => {
  const toml = '[package]\nname = "estiba"\nversion = "0.3.1"\n\n[dependencies]\nfoo = { version = "9.9.9" }\n';
  assert.equal(manifestVersionFromToml(toml), "0.3.1");
});

// Runs resolve() against a repository whose published releases are `released`
// and whose `branch` already contains the commit being built.
async function resolveWith({ eventName, inputs = {}, manifest, released = [], branch }) {
  const outputs = {};
  const compared = [];
  const github = {
    paginate: async () =>
      released.map((tag_name, index) => ({
        tag_name,
        draft: false,
        published_at: new Date(Date.UTC(2026, 11, 1 + index)).toISOString(),
      })),
    rest: {
      repos: {
        listReleases: () => {},
        compareCommitsWithBasehead: async ({ basehead }) => {
          compared.push(basehead);
          return { data: { status: basehead.endsWith(`...${branch}`) ? "identical" : "diverged" } };
        },
      },
    },
  };
  await resolve({
    github,
    context: { eventName, sha: "a".repeat(40), runNumber: 7, repo: { owner: "o", repo: "r" } },
    core: { setOutput: (key, value) => (outputs[key] = value), info: () => {}, notice: () => {} },
    fs: { readFileSync: () => `[package]\nversion = "${manifest}"\n` },
    inputs,
  });
  return { outputs, compared };
}

test("a push to main releases the version in Cargo.toml", async () => {
  const { outputs } = await resolveWith({ eventName: "push", manifest: "0.2.0", released: ["v0.1.0"], branch: "main" });
  assert.equal(outputs.channel, "stable");
  assert.equal(outputs.tag, "v0.2.0");
  assert.equal(outputs.should_release, "true");
  assert.equal(outputs.previous_tag, "v0.1.0");
});

test("a push to main with a version that is already out releases nothing", async () => {
  const { outputs } = await resolveWith({ eventName: "push", manifest: "0.1.0", released: ["v0.1.0"], branch: "main" });
  assert.equal(outputs.should_release, "false");
});

test("a manual stable run refuses a version that is already out", async () => {
  await assert.rejects(
    resolveWith({
      eventName: "workflow_dispatch",
      inputs: { channel: "stable" },
      manifest: "0.1.0",
      released: ["v0.1.0"],
      branch: "main",
    }),
    /already been released/,
  );
});

test("stable is cut from main only and nightly from develop only", async () => {
  await assert.rejects(resolveWith({ eventName: "push", manifest: "0.2.0", branch: "develop" }), /not on main/);
  await assert.rejects(
    resolveWith({ eventName: "workflow_dispatch", inputs: { channel: "nightly" }, manifest: "0.2.0", branch: "main" }),
    /not on develop/,
  );
  const { outputs } = await resolveWith({
    eventName: "workflow_dispatch",
    inputs: { channel: "nightly" },
    manifest: "0.2.0",
    branch: "develop",
  });
  assert.match(outputs.tag, /^v0\.2\.0-nightly\.\d{8}\.7$/);
});
