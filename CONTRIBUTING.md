# Contributing

One person maintains Estiba. A small fix for a real bug is the most likely thing to be merged. For a feature or a larger change, open an [issue](https://github.com/UlloaSP/estiba/issues) first, so nobody writes code that will not go in.

This page covers how a change travels: the branches, the pull request, which kind of merge to use, and how a release goes out.

## Branches

| Branch            | What it holds                                           | How changes arrive                                              |
| ----------------- | ------------------------------------------------------- | --------------------------------------------------------------- |
| `main`            | Released code. Each stable release is a commit here.    | A pull request from `develop` or `hotfix/*`, as a merge commit. |
| `develop`         | The next release. Nightly builds come from here.        | A pull request from `feature/*`, squashed.                      |
| `feature/<topic>` | One change, cut from `develop`.                         | Your commits.                                                   |
| `hotfix/<topic>`  | An urgent fix to the released version, cut from `main`. | Your commits.                                                   |

`develop` is the default branch, so a new clone starts there and a new pull request targets it.

Nobody pushes to `main` or `develop`. GitHub refuses the push: both branches only take pull requests, the checks have to pass first, and they cannot be force-pushed or deleted.

## A change, start to finish

```
git switch develop
git pull
git switch -c feature/treemap-zoom
```

Work and commit as often as you like. These commits do not reach `develop`, so they do not need to be tidy.

Before you open the pull request, run the checks that CI runs:

```
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Then push and open it:

```
git push -u origin feature/treemap-zoom
gh pr create --base develop
```

If `develop` has moved and your branch conflicts with it, bring it up to date with `git merge origin/develop` or with a rebase. The pull request is squashed either way, so use the one you prefer.

When the checks are green, merge it. The branch is deleted for you.

```
gh pr merge --squash
```

## Pull requests

- **Title.** English, imperative, no prefix: `Zoom the treemap into a folder`. The title becomes the commit on `develop` and a line in the release notes, so write it for someone reading those.
- **Body.** The problem in a sentence or two, then how you fixed it. Under Verification, say what you ran and what you saw. "Tests pass" is not enough for a change to the interface.
- **Screenshots.** A change to the interface needs a before and an after. Upload them to the pull request. Do not commit them, and do not show your own files in them.
- **One problem.** Include everything that one change needs, the docs too. A cleanup or a second fix goes in its own pull request.

## Which merge to use

| From → to               | Merge        | Command                |
| ----------------------- | ------------ | ---------------------- |
| `feature/*` → `develop` | Squash       | `gh pr merge --squash` |
| `develop` → `main`      | Merge commit | `gh pr merge --merge`  |
| `hotfix/*` → `main`     | Merge commit | `gh pr merge --merge`  |
| `main` → `develop`      | Merge commit | `gh pr merge --merge`  |

**Squash into `develop`.** The commits on a feature branch are work in progress. Squashing leaves one commit per pull request on `develop`, named by the pull request's title. The history reads as a list of changes, and undoing a change means reverting one commit.

**Merge commit into `main`.** `main` has to contain the very commits that `develop` has. A squash would put a new commit on `main` that `develop` does not have, and the next release would conflict with it. The merge commit also marks each release in the history. For the same reason, when `main` goes back into `develop` after a hotfix, that is a merge commit too.

**Never rebase-merge.** It is turned off for the repository.

GitHub enforces most of this: `main` only offers the merge commit, and `develop` offers squash and merge commit. Choosing squash for a feature and merge commit for `main` coming back is up to you.

## Releases

There are two channels, and neither needs a tag made by hand.

**Nightly** builds are automatic. Every hour, the Release workflow looks at `develop`. If it has new commits and the last nightly is at least six hours old, it publishes a pre-release named like `v0.2.0-nightly.20261209.41`. To pause them, set the repository variable `PAUSE_NIGHTLY` to `true`.

**Stable** releases go out when `develop` is merged into `main`:

1. On `develop`, raise the version. This is an ordinary pull request from a feature branch:

   ```
   git switch -c feature/release-0.2.0
   node .github/scripts/set-version.cjs 0.2.0
   git commit -am "Release 0.2.0"
   ```

2. Open a pull request from `develop` to `main`, titled `Release 0.2.0`:

   ```
   gh pr create --base main --head develop --title "Release 0.2.0"
   ```

3. Merge it with a merge commit: `gh pr merge --merge`.

The push to `main` starts the Release workflow. It builds the x64 and ARM64 exes and an installer for each, creates the tag `v0.2.0`, and publishes the release as the latest one. If the version in `Cargo.toml` is already released, the workflow publishes nothing, so a merge into `main` that does not raise the version is harmless.

Nothing has to go back to `develop` afterwards. `main` only gained the merge commit.

### The installer

`installer/estiba.iss` is an [Inno Setup](https://jrsoftware.org/isinfo.php) script. The Release workflow builds it with `installer/build.ps1`, then installs the result on the runner and uninstalls it with `installer/check.ps1`, so a release with a broken installer does not go out. A pull request that touches `installer/` gets the same check, with a stand-in for the exe.

The installer is for one user and needs no administrator rights. That is on purpose: Estiba replaces its own exe when it updates, and it could not do that under `Program Files`. Do not run `installer/check.ps1` on your own computer unless you mean to: it uninstalls the Estiba it finds.

### winget

Estiba is not in winget yet. A stable release writes its manifest and leaves it on the workflow run, as the artifact `winget-manifest`. Sending it is done by hand:

1. Download it: `gh run download <run> -n winget-manifest -D winget`.
2. Check it: `winget validate --manifest winget/manifests/u/UlloaSP/Estiba/0.2.0`.
3. Copy that folder into a fork of [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs), at the same path, and open a pull request there.

The publisher's name in `.github/scripts/winget-manifest.cjs` has to be the one in `installer/estiba.iss`: winget compares the manifest with what the installer tells Windows.

## Hotfixes

Use a hotfix when the stable release has a bug that cannot wait and `develop` is not ready to release.

1. Cut the branch from `main`, fix the bug, and raise the patch version:

   ```
   git switch -c hotfix/crash-on-empty-drive origin/main
   node .github/scripts/set-version.cjs 0.2.1
   ```

2. Open a pull request to `main` and merge it with a merge commit. The release goes out as in a normal one.
3. Open a pull request from `main` to `develop` and merge it with a **merge commit**, not a squash, so that `develop` contains the same fix commits as `main`:

   ```
   gh pr create --base develop --head main --title "Merge the 0.2.1 hotfix into develop"
   gh pr merge --merge
   ```

   If `develop` already raised its version, the two version lines conflict. Keep the one from `develop`.

## Languages

Estiba is written in English, and each text is the key its translations are looked up by. A text with no translation is drawn in English.

In the code, a text the user reads goes through `src/lang.rs`:

- `t("Open")` for a text as it is.
- `tf!("Renamed {}.", name)` for a sentence with values. A translation moves them where it needs them: `{}` takes the next one, and `{0}`, `{1}` take them by their place.
- `tn!(count, "{} file stayed.", "{} files stayed.")` for a sentence that counts something, written once for one and once for more. `files::plural(count, "file", "files")` does the same for a bare `3 files`.
- `en!("Later")` for a text kept in a table or a struct and handed to `t` where it is drawn.
- `tc!("Marked", "one picture")` for a text that says something else in another place, where one translation cannot serve both. The note tells them apart: a language file has the line `"Marked|one picture"`, and English draws `Marked`. It is also the way to a shorter translation where a button or a narrow column has no room for the usual one.

Keys, file names, paths, sizes and the digits of dates are not translated.

To add a language:

1. Copy `assets/lang/es.json` to a file named by the language's code, such as `assets/lang/fr.json`, and translate the right-hand side of each line. Keep the `{}` of a sentence: use `{0}`, `{1}` to change their order.
2. Add a line to `LANGUAGES` in `src/lang.rs` with the code, the name the language gives itself, and the number Windows has for it (the low ten bits of its language ID: `0x0C` for French).

`cargo test` fails while a file has no words for a text of the code, has words for a text the code no longer says, or has a sentence whose values differ from the English. A language with more than two forms for a number of things, as Polish or Arabic have, cannot be written yet.

## Setup

You need Windows, the MSVC build tools and rustup. The toolchain is pinned in `rust-toolchain.toml` and installs itself on the first build.

```
git clone https://github.com/UlloaSP/estiba
cd estiba
cargo run
```

[AGENTS.md](./AGENTS.md) explains how the code is organised and what to check before a change is done. It is written for coding agents, and it is just as useful to a person.
