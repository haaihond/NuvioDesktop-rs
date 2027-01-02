# Publish a Nuvio-rs beta

Use [Build Desktop Release](https://github.com/haaihond/NuvioDesktop-rs/actions/workflows/desktop-release.yml)
on `main`. It builds the Windows installer, four Linux packages, the AppImage update file and
both macOS disk images from the same commit, with `dist`, Nuvio sign-in and the
[configured integrations](installer-review.md#optional-integrations).

## Prepare the version

Run this from the repository root with Python 3.11 or newer. It increments the beta number
in the desktop Cargo manifest and lockfile. Review the diff before committing.

```sh
python3 .github/scripts/publish-beta.py bump
```

Optionally write the highlights in `docs/releases/<version>.md`, for example
[0.1.0-beta.5.md](releases/0.1.0-beta.5.md). Otherwise the workflow lists recent application
commits since the previous beta. It adds download links, installation requirements,
signing status and a comparison link.

## Choose a release path

**Review first.** Push the version change to `main` with an ordinary commit message.
Open **Actions → Build Desktop Release → Run workflow** and select a mode.

| Mode | Result |
| --- | --- |
| `dry-run` (default) | Check the version and tag, preview release notes and see which integrations are configured. No compilation or uploads. |
| `build-only` | Build all platforms or one target and keep artifacts for seven days. No release. |
| `draft` | Build and verify all installers and attach them to a GitHub prerelease draft. Review the draft, keep **Set as a pre-release** checked and publish it in GitHub without rebuilding. |
| `publish` | Enter the exact new tag, including `v`. Build everything and publish automatically after checks pass. |

**Publish from a version commit.** Alternatively, push a commit changing `apps/desktop-gpui/Cargo.toml`
to `main` with the entire commit message `Publish beta v0.1.0-beta.6` (substitute the actual tag).
This starts the same workflow in `publish` mode. No separate dispatch or tag push is needed.
Do not start a second release for the same version.

## Verification and recovery

The platform jobs run concurrently with **Run Tests**. Windows checks the shaders, application
and installer lifecycle. Its additional OCR and MSYS2 checks remain available from **Build Windows**.
Linux and macOS run their playback and window checks. A separate read-only runner repeats
the Wayland login-screen check against the actual Debian package.

The publisher requires passing CI for that exact commit, successful platform jobs, matching
artifact digests, valid package formats and matching checksums. Only the final job has write
access. It stages the installers, `SHA256SUMS` and `gpui-release.json`, verifies the uploaded
bytes and checks the published tag. It never replaces existing assets or moves a tag.

If a job fails, inspect the logs and use **Re-run failed jobs** before the artifacts expire.
The publisher then uses the newest artifact of each platform. An interrupted upload or
publication can resume on the same draft with identical files and a tag at the same commit. If the
bytes or source differ, inspect the draft and resolve the conflict before retrying. After publication check
[Releases](https://github.com/haaihond/NuvioDesktop-rs/releases) and [update discovery](updater.md).
Signing and notarization are separate from these checks.
