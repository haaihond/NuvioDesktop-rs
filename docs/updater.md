# Downloading beta updates

In a build from this repository's platform workflows, Nuvio-rs looks for a newer beta once after it starts. If there is one, a bar at the top of the window tells of it, as in Nuvio Desktop:

- **Update** downloads the installer to your Downloads folder, checks it, opens it and closes the app. An AppImage replaces itself and starts again.
- The **i** button shows what is new.
- The **X** closes the bar until the next start.

Without a connection or a newer version nothing is shown. A Flatpak shows no bar. Nothing is downloaded until you choose **Update**.

You can also go to **Settings → About → Check for updates**. Nuvio-rs checks the ten most recent [GitHub releases](https://github.com/haaihond/NuvioDesktop-rs/releases) when you click.

1. Choose **Download Nuvio-rs** next to the newer version. The filename and download size appear below it. You can follow progress or cancel on the About page.
2. Choose **Show downloaded update** to find the verified installer in your Downloads folder. If a file with that name already exists, move it before retrying.
3. Check the publisher and platform signature, then [install the package](../README.md#install-a-beta) for your system. From the About page the app leaves installation and restart to you.

**Open Nuvio-rs releases** opens GitHub in your browser if you want to read the release notes or download another package.

## How the app selects and verifies a download

A candidate must be a published GitHub prerelease with a numbered beta tag such as `v0.1.0-beta.1`. It must have a nonempty uploaded `gpui-release.json` inventory and the matching installer for your platform and architecture. On Linux a file named `package` beside the program identifies the installed format as `deb`, `rpm`, `appimage` or `flatpak`. A copy without that file accepts any of them in that order. On macOS the app prefers the native disk image over a universal one. The app compares version components numerically, so beta 10 follows beta 9. Development builds with a plain version such as `0.1.0` count as beta 0 of that version.

The checker ignores drafts, stable releases, other prerelease channels and incomplete uploads. Downloads require a GitHub SHA-256 digest and are limited to 2 GiB. The app constructs the download URL from the project, validated tag and exact filename. It checks the byte count and hash before saving the installer under its final name. This verifies that the file matches the GitHub upload. It does not authenticate the publisher.

The AppImage also names the `.zsync` file of the newest beta, so tools such as AppImageUpdate can fetch only what changed. Nuvio-rs does not start them.

For a local build, set `NUVIO_GPUI_RELEASE_PAGE` to `https://github.com/haaihond/NuvioDesktop-rs/releases` in the build environment to enable these actions. An unset or different URL leaves them hidden.

- [Release discovery and controls](../apps/desktop-gpui/src/desktop/release_check.rs)
- [The bar at the top of the window](../apps/desktop-gpui/src/desktop/update_banner.rs)
- [Downloads and verification](../apps/desktop-gpui/src/desktop/release_download.rs)
- [Staging files for a release](../apps/desktop-gpui/tools/package-native/RELEASE.md)
