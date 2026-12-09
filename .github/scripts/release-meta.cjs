// Decides what a run of the Release workflow builds and what it is called.
//
// Three channels:
//   stable   A tag push (vX.Y.Z), or a manual run. A manual run builds the
//            commit of the latest published nightly, so stable only ever ships
//            a build that nightly users have already run.
//   nightly  Scheduled. Skipped unless main has new commits since the last
//            nightly and the last nightly is old enough.
//   preview  Manual only. Exercises the whole pipeline and stops at a draft
//            release that nobody is offered.

const MINIMUM_NIGHTLY_GAP_MS = 6 * 60 * 60 * 1000;

const STABLE_TAG = /^v(\d+)\.(\d+)\.(\d+)$/;
const NIGHTLY_TAG = /^v(\d+\.\d+\.\d+)-nightly\.\d{8}\.\d+$/;
const VERSION = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

function parseCore(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)/.exec(version);
  if (!match) throw new Error(`Not a version: ${version}`);
  return match.slice(1, 4).map(Number);
}

function compareCore(a, b) {
  for (let i = 0; i < 3; i += 1) {
    if (a[i] !== b[i]) return a[i] - b[i];
  }
  return 0;
}

// The version the next stable release will carry: the manifest version, unless
// that one (or a later one) has already shipped, in which case the patch after
// the newest stable tag.
function nextVersion({ manifestVersion, tags }) {
  const manifest = parseCore(manifestVersion);
  let newestStable;
  for (const tag of tags) {
    const match = STABLE_TAG.exec(tag);
    if (!match) continue;
    const core = match.slice(1, 4).map(Number);
    if (!newestStable || compareCore(core, newestStable) > 0) newestStable = core;
  }
  if (newestStable && compareCore(newestStable, manifest) >= 0) {
    return `${newestStable[0]}.${newestStable[1]}.${newestStable[2] + 1}`;
  }
  return manifest.join(".");
}

function utcDateStamp(date) {
  return date.toISOString().slice(0, 10).replaceAll("-", "");
}

function prereleaseMeta({ channel, manifestVersion, tags, date, runNumber, sha }) {
  const base = nextVersion({ manifestVersion, tags });
  const version = `${base}-${channel}.${utcDateStamp(date)}.${runNumber}`;
  const label = channel === "nightly" ? "Nightly" : "Preview";
  return {
    channel,
    version,
    tag: `v${version}`,
    name: `Estiba ${label} ${version} (${sha.slice(0, 12)})`,
    prerelease: true,
    draft: channel === "preview",
    makeLatest: false,
  };
}

function stableMeta({ rawVersion }) {
  const version = rawVersion.replace(/^v/, "");
  if (!VERSION.test(version)) throw new Error(`Invalid release version: ${rawVersion}`);
  const final = !version.includes("-");
  return {
    channel: "stable",
    version,
    tag: `v${version}`,
    name: `Estiba v${version}`,
    prerelease: !final,
    draft: false,
    makeLatest: final,
  };
}

// The newest tag of the same kind, for the "what changed" link in the notes.
function previousTag({ channel, tags, currentTag }) {
  const sameKind = channel === "stable" ? STABLE_TAG : NIGHTLY_TAG;
  return tags.find((tag) => tag !== currentTag && sameKind.test(tag)) ?? "";
}

function manifestVersionFromToml(toml) {
  const packageSection = /\[package\]([\s\S]*?)(\n\[|$)/.exec(toml)?.[1] ?? "";
  const version = /^version\s*=\s*"([^"]+)"/m.exec(packageSection)?.[1];
  if (!version) throw new Error("Cargo.toml has no [package] version.");
  return version;
}

async function listReleases({ github, context }) {
  const releases = await github.paginate(github.rest.repos.listReleases, {
    ...context.repo,
    per_page: 100,
  });
  return releases.filter((release) => !release.draft && release.published_at);
}

function latestNightly(releases) {
  let latest;
  for (const release of releases) {
    if (!NIGHTLY_TAG.test(release.tag_name)) continue;
    if (!latest || Date.parse(release.published_at) > Date.parse(latest.published_at)) {
      latest = release;
    }
  }
  return latest;
}

async function shouldReleaseNightly({ github, context, core, releases, now = Date.now() }) {
  const last = latestNightly(releases);
  if (!last) {
    core.info("No published nightly found. Proceeding.");
    return true;
  }
  if (now - Date.parse(last.published_at) < MINIMUM_NIGHTLY_GAP_MS) {
    core.info(`Nightly ${last.tag_name} was published less than six hours ago. Skipping.`);
    return false;
  }
  const { data: comparison } = await github.rest.repos.compareCommitsWithBasehead({
    ...context.repo,
    basehead: `${last.tag_name}...${context.sha}`,
    per_page: 1,
  });
  if (comparison.status !== "ahead") {
    core.info(`This commit is ${comparison.status} relative to ${last.tag_name}. Skipping.`);
    return false;
  }
  core.info(`New commits since ${last.tag_name}.`);
  return true;
}

async function assertOnDefaultBranch({ github, context, sha }) {
  const branch = context.payload.repository?.default_branch ?? "main";
  const { data: comparison } = await github.rest.repos.compareCommitsWithBasehead({
    ...context.repo,
    basehead: `${sha}...${branch}`,
    per_page: 1,
  });
  if (comparison.status !== "ahead" && comparison.status !== "identical") {
    throw new Error(`Commit ${sha} is not on ${branch}. Releases are cut from ${branch} only.`);
  }
}

async function resolve({ github, context, core, fs, inputs }) {
  const dispatchChannel = inputs.channel || "preview";
  const channel =
    context.eventName === "schedule"
      ? "nightly"
      : context.eventName === "workflow_dispatch"
        ? dispatchChannel
        : "stable";

  const releases = await listReleases({ github, context });
  const tags = releases
    .slice()
    .sort((a, b) => Date.parse(b.published_at) - Date.parse(a.published_at))
    .map((release) => release.tag_name);

  let ref = context.sha;
  let shouldRelease = true;
  let meta;

  if (channel === "stable") {
    let rawVersion;
    if (context.eventName === "workflow_dispatch") {
      const nightly = latestNightly(releases);
      if (!nightly) {
        throw new Error("No published nightly found. Stable releases build the latest nightly.");
      }
      const { data: commit } = await github.rest.repos.getCommit({
        ...context.repo,
        ref: nightly.tag_name,
      });
      ref = commit.sha;
      rawVersion = inputs.version || NIGHTLY_TAG.exec(nightly.tag_name)[1];
      core.notice(`Stable release builds ${ref}, the commit shipped by ${nightly.tag_name}.`);
    } else {
      rawVersion = context.ref.replace(/^refs\/tags\//, "");
    }
    await assertOnDefaultBranch({ github, context, sha: ref });
    meta = stableMeta({ rawVersion });
    if (tags.includes(meta.tag)) throw new Error(`${meta.tag} has already been released.`);
  } else {
    if (channel === "nightly") {
      await assertOnDefaultBranch({ github, context, sha: ref });
      if (context.eventName === "schedule") {
        shouldRelease = await shouldReleaseNightly({ github, context, core, releases });
      }
    }
    meta = prereleaseMeta({
      channel,
      manifestVersion: manifestVersionFromToml(fs.readFileSync("Cargo.toml", "utf8")),
      tags,
      date: new Date(),
      runNumber: context.runNumber,
      sha: ref,
    });
  }

  const outputs = {
    ref,
    should_release: String(shouldRelease),
    channel: meta.channel,
    version: meta.version,
    tag: meta.tag,
    name: meta.name,
    prerelease: String(meta.prerelease),
    draft: String(meta.draft),
    make_latest: String(meta.makeLatest),
    previous_tag: previousTag({ channel: meta.channel, tags, currentTag: meta.tag }),
  };
  for (const [key, value] of Object.entries(outputs)) core.setOutput(key, value);
  core.info(JSON.stringify(outputs, null, 2));
}

module.exports = {
  latestNightly,
  manifestVersionFromToml,
  nextVersion,
  prereleaseMeta,
  previousTag,
  resolve,
  stableMeta,
};
