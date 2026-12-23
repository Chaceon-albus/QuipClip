# Releasing QuipClip

This document gives the steps of a release. ADR 034 gives the reasons for the rules.

Each release is a GitHub immutable release. After the publish, nobody can move its tag,
and nobody can add, change, or delete its assets. When somebody deletes an immutable
release, nobody can use its tag again. When a published release is wrong, release the
next patch version.

## The version

`src-tauri/Cargo.toml` holds the only copy of the application version, in its `[package]`
table. `src-tauri/Cargo.lock` repeats it, and cargo writes that copy. `package.json` and
`src-tauri/tauri.conf.json` have no `version` field. Tauri reads the version from
`Cargo.toml`.

Do not edit the version by hand. Do not run `npm version` or `pnpm version`, because they
add a `version` field to `package.json`.

A release version is `MAJOR.MINOR.PATCH`, for example `0.2.0`. It has no pre-release part
such as `-beta.1`. `MAJOR` and `MINOR` are 255 or less, and `PATCH` is 65535 or less.
These are the limits of an MSI product version. The release has no MSI package, but the
limits stay (ADR 071). A pre-release also has a release version. See
[Pre-releases](#pre-releases).

| Command                                       | Result                                                   |
| --------------------------------------------- | -------------------------------------------------------- |
| `pnpm version:check`                          | Exits 1 when the version has a second copy               |
| `pnpm version:check --tag v0.2.0`             | Also exits 1 when the tag is not the release tag         |
| `pnpm version:bump patch`                     | `0.1.0` becomes `0.1.1`                                  |
| `pnpm version:bump minor`                     | `0.1.0` becomes `0.2.0`                                  |
| `pnpm version:bump major`                     | `0.1.0` becomes `1.0.0`                                  |
| `pnpm version:bump 0.3.0`                     | `0.1.0` becomes `0.3.0`. The new version must be higher. |
| `node scripts/version.mjs show`               | Prints only the version, for a workflow step             |
| `node scripts/version.mjs check --tag "$TAG"` | The check that the release workflow runs first           |

`pnpm test` also runs the check, so the gate and CI fail when a second copy appears.

The release tag is `v` and the version, for example `v0.2.0`. It is an annotated tag on a
commit on `main`.

Write the version with the `v` in the subject of the release commit, in the tag message,
and in the release title. The subject of the release commit is
`chore(tauri): release v0.2.0`. The tag message and the release title are
`QuipClip v0.2.0`. `Cargo.toml` keeps the version without the `v`.

## Setup before the first release

A repository administrator does these steps one time.

1. Enable immutable releases. Open **Settings**, then **General**. In the **Releases**
   section, select **Enable release immutability**. An organization owner can also enable
   it for the organization, in the **Releases** section of the repository policies. The
   setting applies only to releases published after it is on.
2. Recommended: add a review before the publish. Open **Settings**, then
   **Environments**. Make an environment with the name `release`, and add **Required
   reviewers**. The `publish` job then waits until a reviewer approves it. While it waits,
   you can inspect the draft and its assets.
   - When you are the only maintainer, do not select **Prevent self-review**. That option
     stops you from approving your own run.
   - When you set **Deployment branches and tags**, include the tag pattern `v*`.
     Otherwise the `publish` job cannot use the environment.
3. Recommended: protect the release tags. Open **Settings**, then **Rules**, then
   **Rulesets**. Make a tag ruleset for `v*` that restricts creations, updates, and
   deletions to the maintainers. An immutable release protects its tag only after the
   publish.

## Pin the FFmpeg download

Step 1 of [Steps](#steps) sends you here before each release. ADR 059 gives the reasons.

The application embeds `src-tauri/resources/ffmpeg-manifest.json`. That file pins the FFmpeg
that the FFmpeg tab of Settings downloads. It holds one FFmpeg release for each release target.
For each file it gives the URL, the size, and the SHA-256. A release must pin the newest FFmpeg
release of each source.

1. Write the manifest again:

   ```bash
   pnpm ffmpeg:manifest
   ```

   The script reads the GitHub API. Set `GITHUB_TOKEN` when the API limits your requests. The
   script sends the token only to `api.github.com`. It exits 1 on a failure, and it prints the
   cause.

2. When `git diff -- src-tauri/resources/ffmpeg-manifest.json` shows no change, the pin is
   current. Go to step 2 of [Steps](#steps).
3. Read the diff. For each target that changed, the new `version` must be higher than the old
   one. When a version is lower, or when a `sha256` changed and its `version` did not, do not
   commit. Run `git restore src-tauri/resources/ffmpeg-manifest.json`, and find the cause.
4. Commit only the manifest. Use the FFmpeg version in the subject:

   ```bash
   git add src-tauri/resources/ffmpeg-manifest.json
   git commit -m "chore(ffmpeg): pin FFmpeg 9.0.2 in the download manifest"
   ```

5. Push the commit to `main`, and wait until CI passes on that commit. CI runs the test that
   parses the embedded manifest. When `main` takes changes only through pull requests, merge
   one.
6. Test the download on Windows and on a Mac with Apple silicon:
   1. Make sure that QuipClip can find no FFmpeg. No FFmpeg must be on `PATH`, in a path in
      Settings, or in the two `bin` folders of the README. On macOS, no FFmpeg must be in
      `/opt/homebrew/bin`, `/usr/local/bin`, `/opt/homebrew/opt/ffmpeg-full/bin` or
      `/usr/local/opt/ffmpeg-full/bin`. When the `bin` folder in the local data folder
      holds an earlier download, remove that folder.
   2. Start QuipClip from the commit of step 5. Download FFmpeg from the FFmpeg tab of
      Settings. The status must then show the new version.
7. Go to step 2 of [Steps](#steps).

`pnpm ffmpeg:manifest --check` exits 1 when the manifest differs from a new run.

## Steps

An agent does steps 1 to 4 only when the user asks. The user does each push, the test in step 6
of [Pin the FFmpeg download](#pin-the-ffmpeg-download), and each step after step 4.

1. Update your local `main`. Make sure that `src-tauri/Cargo.toml` and `src-tauri/Cargo.lock`
   have no uncommitted changes. The bump refuses to start when they have changes. Then do
   [Pin the FFmpeg download](#pin-the-ffmpeg-download).
2. Run the bump:

   ```bash
   pnpm version:bump minor
   ```

   The script changes the two files and prints the next commands. When `cargo update`
   fails, or when you press Ctrl-C, the script restores the two files. If a file stays
   changed after an interruption, run
   `git restore src-tauri/Cargo.toml src-tauri/Cargo.lock`.

3. Make sure that `git diff` shows only the `version` line of `src-tauri/Cargo.toml` and
   the `quipclip` entry of `src-tauri/Cargo.lock`.
4. Commit only the two files:

   ```bash
   git add src-tauri/Cargo.toml src-tauri/Cargo.lock
   git commit -m "chore(tauri): release v0.2.0"
   ```

5. Push the commit to `main`. Wait until CI passes on that commit. When `main` takes
   changes only through pull requests, merge one, and use the merged commit on `main` in
   step 6.
6. Make the annotated tag on that commit, and check it:

   ```bash
   git tag -a v0.2.0 -m "QuipClip v0.2.0"
   pnpm version:check --tag v0.2.0
   ```

7. Push the tag. The push starts the release workflow.

   ```bash
   git push origin v0.2.0
   ```

8. Open the **Actions** tab, and follow the **Release** run. When the `release`
   environment has required reviewers, the `publish` job waits. Then open the
   **Releases** page, and inspect the draft:
   - The title is `QuipClip v0.2.0`, and the draft targets the tagged commit.
   - The draft holds two bundles: one `.dmg` for `aarch64` and one `-setup.exe`. Each
     name has the version. GitHub also shows two source code archives. They are not
     assets of the workflow.
   - On a Mac with Apple silicon, download the `.dmg` from the draft. Open it, and
     start QuipClip. macOS blocks the first start of an app with no Developer ID. Open
     **System Settings**, then **Privacy & Security**, and select **Open Anyway**.
     QuipClip must then start. macOS must not say that the app is damaged.
   - The immutable releases setting is on.

   When all four are correct, approve the `publish` job. For a pre-release, do not set
   the flag yet. See [Pre-releases](#pre-releases).

   Do not publish the draft from its edit form with **Publish release**. That publish
   skips the checks of the `publish` job. When it happened, see the last row of the table
   in [When a job fails](#when-a-job-fails).

9. Make sure that the release shows the **Immutable** label on the **Releases** page.
   Then verify the attestation, and verify a downloaded asset:

   ```bash
   gh release verify v0.2.0 --repo Chaceon-albus/QuipClip
   ```

   ```bash
   gh release download v0.2.0 --repo Chaceon-albus/QuipClip --pattern 'QuipClip_0.2.0_aarch64.dmg'
   ```

   ```bash
   gh release verify-asset v0.2.0 QuipClip_0.2.0_aarch64.dmg --repo Chaceon-albus/QuipClip
   ```

After the publish, you can still edit the title and the notes of the release, and change
whether it is a pre-release or the Latest release.

## Pre-releases

ADR 042 gives the reasons for these rules.

A full release is a published release with no pre-release flag. A pre-release is a
published release with the GitHub pre-release flag. Its version is a release version, so
it has no pre-release part such as `-beta.1`. The release workflow always publishes a full
release. You set the flag after the publish.

Do not set the flag on the draft. The `publish` job asks GitHub to make the release Latest
when its version is higher than the version of each other published full release. The
GitHub REST documentation says that a pre-release cannot be Latest. GitHub can refuse the
request, and the publish step then fails. The release is then still a draft. Clear the
flag on the draft, click **Save draft**, and use **Re-run failed jobs**.

To publish a pre-release:

1. Do steps 1 to 8 of [Steps](#steps).
2. On the **Releases** page, click the pencil icon of the release.
3. Select **This is a pre-release**.
4. Click **Update release**.
5. Look at the **Latest** label on the **Releases** page. A pre-release cannot be Latest.
   When the label is not on the published full release with the highest version, edit
   that release, select **Set as latest release**, and click **Update release**.
6. Do step 9 of [Steps](#steps).

From the publish in step 8 of [Steps](#steps) until you click **Update release**, the
release is a full release, and it can be Latest.

The version of a published pre-release stays used. The next release takes the next
version. The `publish` job compares the new version only with the published full releases.
So a later full release with a lower version than a pre-release can become Latest.

To make a pre-release a full release with the same bundles:

1. On the **Releases** page, click the pencil icon of the release.
2. Clear **This is a pre-release**.
3. When its version is higher than the version of each other published full release,
   select **Set as latest release**. Otherwise, clear it.
4. Click **Update release**.

## The release workflow

`.github/workflows/release.yml` runs these jobs in this order:

| Job       | Token | What it does                                                                          |
| --------- | ----- | ------------------------------------------------------------------------------------- |
| `verify`  | read  | Checks the tag name, that the tag is annotated, and that `main` has the tagged commit |
| `ci`      | read  | Runs `ci.yml` on the tagged commit                                                    |
| `build`   | read  | Builds macOS `aarch64` and Windows `x86_64` as workflow artifacts                     |
| `draft`   | write | Finds or makes the draft, attaches the bundles, and checks the assets                 |
| `publish` | write | Checks the tag and the assets again, publishes, and checks immutability               |

In the workflow, only the `publish` job publishes the release. Before it, the release is a
draft that only the maintainers can see. Do not publish the draft from its edit form, as
step 8 says. `scripts/release-assets.mjs` holds the list of the expected assets.

A new push of the same tag stops the old run.

## When a job fails

A re-run uses the workflow file of the tagged commit. A change to the workflow file on
`main` does not reach a re-run.

Before the publish, no published release of the tag exists. Then you can delete the tag
and make it again, and the version stays the same:

```bash
git push origin --delete v0.2.0
```

```bash
git tag -d v0.2.0
```

| Failed job or step                 | What to do                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `verify`                           | Read the error. Delete the tag, correct the fault, and make the tag again.                                                                                                                                                                                                                                                                                                                                                                                                        |
| `ci` or `build`, temporary cause   | Use **Re-run failed jobs**.                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `ci` or `build`, fault in source   | Correct the fault on `main`. Delete the tag, and make it again on the new commit.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `draft`, published release found   | A published release of this tag exists. Do not run the workflow again. Release the next patch version.                                                                                                                                                                                                                                                                                                                                                                            |
| `draft`, bundle or asset check     | Read the asset list in the log. For a failed upload, use **Re-run failed jobs**. For a wrong bundle name, correct `scripts/release-assets.mjs` on `main`, delete the draft and the tag, and make the tag again.                                                                                                                                                                                                                                                                   |
| `publish`, reviewer rejects        | Nothing is published. Correct the fault, delete the draft and the tag, and make the tag again. To publish with no change, use **Re-run failed jobs**.                                                                                                                                                                                                                                                                                                                             |
| `publish`, no approval             | GitHub stops the wait after 30 days, and then no re-run is possible. An approval after the bundle artifacts expire also fails. In both cases nothing is published. Delete the draft and the tag, and push the tag again.                                                                                                                                                                                                                                                          |
| `publish`, draft or tag check      | First open the **Releases** page. When the release is published, do not delete it, and look for the **Immutable** label. When it is still a draft, nothing is published: find the cause, delete the draft and the tag, and push the correct tag again.                                                                                                                                                                                                                            |
| `publish`, immutability check      | First look for the **Immutable** label on the **Releases** page. When it shows, the release is correct. When it does not show, the release is mutable and its tag is still free. Delete the release, enable immutable releases, and use **Re-run all jobs**.                                                                                                                                                                                                                      |
| `publish`, attestation check       | The release is published. Do not run the workflow again. Run `gh release verify` by hand. When it passes, the release is correct.                                                                                                                                                                                                                                                                                                                                                 |
| Draft published from its edit form | The `publish` job did not check the release. Cancel the **Release** run. Make sure that `gh api repos/Chaceon-albus/QuipClip/commits/refs/tags/v0.2.0 --jq .sha` gives the commit of the run. Then do step 9. When the release shows the **Immutable** label and the tag is correct, do not delete the release. When the tag points at another commit, the release is wrong. Release the next patch version. When the label does not show, use the row of the immutability check. |

## Known limits

- The macOS bundle has an ad-hoc signature and no Developer ID, and nobody notarizes
  it. macOS blocks the first start until the user selects **Open Anyway** in
  **Privacy & Security**. The Windows installer has no signature, so SmartScreen warns at
  the first start. A published release cannot get signed bundles later, so signed bundles
  need a new version.
- A version has no pre-release part, such as `-beta.1`. ADR 034 gives the reason. A
  pre-release also has a release version (ADR 042).
- `release.yml` and `ci.yml` pin their actions to commits, and the pins do not update
  without a change. Update the pins and their comments by hand. Where both files use the
  same action, pin the same commit in both.
- `scripts/install-vulkan-sdk.ps1` pins the version, the size and the SHA-256 of the Vulkan SDK
  for the Windows jobs. Update these pins by hand too. The comment at the start of the script
  gives the steps.
- The Windows runner has no GPU, so no job tests the speech recognition with Vulkan. The last item
  of ADR 092 lists what the built application must confirm.
