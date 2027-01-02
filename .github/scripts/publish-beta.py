"""Plan and publish a beta using only installers from the current desktop workflow."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
import zipfile

REPO = "haaihond/NuvioDesktop-rs"
DESKTOP = Path("apps/desktop-gpui")
# Exact contents of the reusable workflows’ installer artifacts.
PLATFORMS = {
    "windows": {"windows-x64-installer": ["Nuvio-rs-{}-x64-Setup.exe"]},
    "linux": {
        "linux-amd64-all": ["nuvio-rs_{}_amd64.deb", "nuvio-rs-{}.x86_64.rpm", "Nuvio-rs-{}-x86_64.AppImage",
                            "Nuvio-rs-{}-x86_64.AppImage.zsync"],
        "linux-amd64-flatpak": ["Nuvio-rs-{}-x86_64.flatpak"],
    },
    "macos": {
        "macos-arm64-dmg": ["Nuvio-rs-{}-arm64.dmg"],
        "macos-x86_64-dmg": ["Nuvio-rs-{}-x86_64.dmg"],
    },
}


def check(condition, message):
    if not condition:
        raise SystemExit(message)


def api(path, *args):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{REPO}/{path}", *args]))


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def version():
    value = tomllib.loads((DESKTOP / "Cargo.toml").read_text())["package"]["version"]
    check(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+-beta\.[1-9][0-9]*", value), "Expected a numbered beta")
    packages = tomllib.loads((DESKTOP / "Cargo.lock").read_text())["package"]
    check([p["version"] for p in packages if p["name"] == "nuvio-gpui"] == [value],
          "Update the desktop Cargo.lock to match Cargo.toml")
    return value


def bump():
    current = version()
    prefix, number = current.rsplit(".", 1)
    upcoming = f"{prefix}.{int(number) + 1}"
    files = {}
    for path in [DESKTOP / "Cargo.toml", DESKTOP / "Cargo.lock"]:
        data = path.read_bytes()
        field = f'version = "{current}"'.encode()
        check(data.count(field) == 1, f"Ambiguous version in {path}")
        files[path] = data.replace(field, f'version = "{upcoming}"'.encode())
    for path, data in files.items():
        path.write_bytes(data)
    print(f"Prepared v{upcoming}. Review the changes before committing.")


def validate_request(mode, target, confirmation, event, tag):
    check(mode in {"build-only", "dry-run", "draft", "publish"}, "Invalid release mode")
    check(target in {"all", *PLATFORMS}, "Invalid platform")
    check(mode == "build-only" or target == "all", "A release needs every platform")
    if event == "push":
        check(mode == "publish" and confirmation.strip() == "Publish beta " + tag,
              "Expected the exact publication commit message")
    else:
        check(event == "workflow_dispatch", "Unexpected release event")
        if mode == "publish":
            check(confirmation.strip() == tag, f"Enter {tag} to publish")


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def notes(value, source):
    tag = "v" + value
    repo = "https://github.com/" + REPO
    download = f"{repo}/releases/download/{tag}"
    previous = git("tag", "--merged", source, "--list", "v*-beta.*", "--sort=-version:refname").splitlines()
    previous = next((t for t in previous if re.fullmatch(r"v\d+\.\d+\.\d+-beta\.\d+", t) and t != tag), None)
    highlights = Path(f"docs/releases/{value}.md")
    if highlights.exists():
        changes = highlights.read_text(encoding="utf-8").strip()
    else:
        span = f"{previous}..{source}" if previous else source
        changes = git("log", "--no-merges", "--max-count=40", "--format=- %s", span, "--", "apps", "crates", "assets")
    check(changes, "No changes for the release notes")
    compare = f"[All changes since {previous}]({repo}/compare/{previous}...{tag})" if previous else ""
    template = Path(".github/beta-notes.md").read_text(encoding="utf-8")
    return template.format(value=value, number=value.split(".")[-1], tag=tag, source=source,
                           short=source[:7], repo=repo, download=download, changes=changes, compare=compare).strip()


def ensure_untagged(tag, source=None):
    """Stops if the tag exists, unless an interrupted publication left it at `source`."""
    refs = api(f"git/matching-refs/tags/{tag}")
    check(all(r["ref"] != "refs/tags/" + tag or source and r["object"]["sha"] == source for r in refs),
          f"{tag} already exists")


def plan(value, source):
    mode, target = os.environ["MODE"], os.environ["TARGET"]
    tag = "v" + value
    validate_request(mode, target, os.getenv("CONFIRMATION", ""), os.environ["GITHUB_EVENT_NAME"], tag)
    summary = [f"## {tag} · {mode} · {target}", f"Source `{source}` · dist · Nuvio sign-in enabled"]
    for service in ("Trakt", "Simkl", "MDBList", "Premiumize", "Ratings", "TMDB"):
        status = "configured" if os.environ["HAS_" + service.upper()] == "true" else "unset"
        summary.append(f"- {service} — {status}")
        print(f"{service}: {status}")
    if mode != "build-only":
        ensure_untagged(tag)
        summary.extend(["", "## Release notes preview", notes(value, source)])
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as out:
        print("\n".join(summary), file=out)
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print(f"mode={mode}\ntarget={target}\ntag={tag}", file=out)


def validate_ci(source):
    # CI runs in parallel with packaging. Never substitute a passing run from a nearby revision.
    path = f"actions/workflows/run-tests.yml/runs?branch=main&event=push&head_sha={source}&per_page=1"
    for attempt in range(31):
        runs = api(path)["workflow_runs"]
        if runs:
            run = runs[0]
            check(run["path"] == ".github/workflows/run-tests.yml" and run["event"] == "push"
                  and run["head_branch"] == "main" and run["head_repository"]["full_name"] == REPO
                  and run["head_sha"] == source, "Unexpected CI run")
            if run["status"] == "completed":
                check(run["conclusion"] == "success", "Main CI failed. Fix CI before publishing.")
                return
        if attempt < 30:
            time.sleep(15)
    raise SystemExit("Waiting for main CI timed out. Rerun this job after CI succeeds.")


def inspect_package(file, version):
    # What each kind of file begins with.
    marks = {".rpm": (0, b"\xed\xab\xee\xdb"), ".AppImage": (0, b"\x7fELF\x02\x01"),
             ".flatpak": (0, b"flatpak\0\1\0\x89\xe5")}
    with file.open("rb") as stream:
        if mark := marks.get(file.suffix):
            check(stream.read(len(mark[1])) == mark[1], "Unexpected contents of " + file.name)
            if file.suffix == ".AppImage":
                stream.seek(8)
                check(stream.read(3) == b"AI\x02", "Invalid AppImage")
        elif file.suffix == ".zsync":
            check(f"\nFilename: {file.stem}\n".encode() in stream.read(1024), "Unexpected zsync file")
        elif file.suffix == ".exe":
            # The NSIS bootstrap can be a 32-bit process with a 64-bit payload.
            check(stream.read(2) == b"MZ", "Invalid Windows installer")
            stream.seek(60)
            stream.seek(int.from_bytes(stream.read(4), "little"))
            check(stream.read(4) == b"PE\0\0", "Invalid PE header")
        elif file.suffix == ".dmg":
            stream.seek(-512, 2)
            check(stream.read(4) == b"koly", "Invalid DMG trailer")
        else:
            check(file.suffix == ".deb", "Unexpected kind of package: " + file.name)

            def field(key):
                return subprocess.check_output(["dpkg-deb", "-f", file, key], text=True).strip()
            check(field("Package") == "nuvio-rs" and field("Version") == version
                  and field("Architecture") == "amd64" and "libmpv2" in field("Depends"),
                  "Unexpected Debian package metadata")


def collect(base, platforms, source, version):
    # The caller's needs graph checks job success. Its own run is still in progress.
    run_id = os.environ["GITHUB_RUN_ID"]
    run = api(f"actions/runs/{run_id}")
    check(run["head_sha"] == source and run["head_branch"] == "main"
          and run["head_repository"]["full_name"] == REPO and run["event"] == os.environ["GITHUB_EVENT_NAME"]
          and run["path"] == ".github/workflows/desktop-release.yml", "Unexpected build origin")
    entries = api(f"actions/runs/{run_id}/artifacts?per_page=100")["artifacts"]
    return [file for platform in platforms for stem, templates in PLATFORMS[platform].items()
            for file in unpack(base, entries, f"{stem}-account-dist-{source}", [t.format(version) for t in templates],
                               version)]


def unpack(base, entries, title, names, version):
    matches = [a for a in entries if a["name"] == title and not a["expired"]]
    check(matches, f"Expected a current artifact named {title}")
    # A job that is run again leaves the artifact of its failed attempt behind.
    artifact = max(matches, key=lambda a: a["id"])
    zip_path = base / (title + ".zip")
    with zip_path.open("wb") as target:
        subprocess.run(["gh", "api", f"repos/{REPO}/actions/artifacts/{artifact['id']}/zip"],
                       check=True, stdout=target)
    check("sha256:" + checksum(zip_path) == artifact["digest"], f"Wrong artifact digest of {title}")
    files = []
    # Copy only the expected installers, never execute anything from the archive.
    with zipfile.ZipFile(zip_path) as z:
        check(sorted(z.namelist()) == sorted([*names, "SHA256SUMS"]), "Unexpected archive entries")
        check(z.getinfo("SHA256SUMS").file_size < 4096, "Unexpected archive size")
        sums = z.read("SHA256SUMS").decode("utf-8-sig").split("\n")
        rows = [re.fullmatch(r"([a-fA-F0-9]{64})\s+\*?(?:\./)?(\S+)\s*", row) for row in sums if row.strip()]
        check(all(rows) and sorted(row[2] for row in rows) == sorted(names), "Unexpected list of checksums")
        listed = {row[2]: row[1].lower() for row in rows}
        for name in names:
            check(0 < z.getinfo(name).file_size < 500_000_000, "Unexpected archive size")
            file = base / name
            with z.open(name) as src, file.open("xb") as dest:
                shutil.copyfileobj(src, dest)
            check(listed[name] == checksum(file), "Wrong checksum for " + name)
            inspect_package(file, version)
            print(f"Verified {name}   {file.stat().st_size} bytes   SHA256 {checksum(file)}", flush=True)
            files.append(file)
    zip_path.unlink()
    return files


def debian(files):
    package, = [file for file in files if file.suffix == ".deb"]
    return package


def get_draft(version, source):
    tag = "v" + version
    releases = api("releases?per_page=100")
    existing = [r for r in releases if r["tag_name"] == tag]
    if existing:
        check(len(existing) == 1 and existing[0]["draft"] and existing[0]["prerelease"]
              and existing[0]["target_commitish"] == source, "A different release already exists")
        return existing[0]["id"]
    title = "Nuvio-rs " + version.replace("-beta.", " Beta ")
    draft = api("releases", "--method", "POST", "-f", "tag_name=" + tag, "-f", "target_commitish=" + source,
                "-f", "name=" + title, "-f", "body=" + notes(version, source),
                "-F", "draft=true", "-F", "prerelease=true", "-f", "make_latest=false")
    return draft["id"]


def publish(base, version, source):
    tag = "v" + version
    mode = os.environ["MODE"]
    check(mode in {"draft", "publish"} and os.environ["RELEASE_TAG"] == tag, "Unexpected release plan")
    ensure_untagged(tag, source)
    validate_ci(source)
    packages = collect(base, PLATFORMS, source, version)
    check(checksum(debian(packages)) == os.environ["VERIFIED_DEB"], "Linux package changed after verification")
    out = base / "release"
    stage = DESKTOP / "tools/package-native/stage_release.py"
    subprocess.run([sys.executable, "-B", stage, "--output", out, *packages], check=True)
    metadata = out / "gpui-release.json"
    data = json.loads(metadata.read_text())
    data.update(authorization="manual-download-only", channel="beta", tag=tag, source_commit=source)
    metadata.write_text(json.dumps(data, indent=2) + "\n")
    subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=out, check=True)
    files = {f.name: f for f in out.iterdir()}
    check(set(files) == {*(p.name for p in packages), "SHA256SUMS", metadata.name},
          "Unexpected staged assets")

    def verify(assets):
        check(assets.keys() <= files.keys(), "Unexpected release asset")
        for name, asset in assets.items():
            f = files[name]
            check(asset["state"] == "uploaded" and asset["size"] == f.stat().st_size
                  and asset["digest"] == "sha256:" + checksum(f), "Incorrect uploaded bytes for " + name)

    path = f"releases/{get_draft(version, source)}"

    def draft_assets():
        draft = api(path)
        check(draft["draft"] and draft["prerelease"] and draft["tag_name"] == tag
              and draft["target_commitish"] == source and draft["body"], "Unexpected prerelease draft")
        return {a["name"]: a for a in draft["assets"]}

    existing = draft_assets()
    verify(existing)
    for name in sorted(files.keys() - existing.keys()):
        subprocess.run(["gh", "release", "upload", tag, files[name], "--repo", REPO], check=True)
    ready = draft_assets()
    verify(ready)
    check(ready.keys() == files.keys(), "Incomplete upload")
    ensure_untagged(tag, source)
    if mode == "draft":
        report("Review draft", api(path)["html_url"])
        return
    for wait in (10, 30, None):
        try:
            release = api(path, "--method", "PATCH", "-F", "draft=false", "-F", "prerelease=true",
                          "-f", "make_latest=false", "-f", "target_commitish=" + source)
            break
        except (subprocess.CalledProcessError, json.JSONDecodeError):
            # GitHub can lose the answer. Sending the same values again changes nothing more.
            if wait is None:
                raise
            time.sleep(wait)
    check(not release["draft"] and release["prerelease"], "Expected a published prerelease")
    check(api("git/ref/tags/" + tag)["object"]["sha"] == source, "Unexpected published tag")
    report("Published beta", release["html_url"])


def report(title, url):
    print(url)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as out:
        print(f"## [{title}]({url})", file=out)


if __name__ == "__main__":
    if sys.argv[1:] == ["bump"]:
        bump()
        sys.exit(0)
    check(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_REF"] == "refs/heads/main",
          "Run on the release repository's main branch")
    source = os.environ["GITHUB_SHA"]
    check(re.fullmatch(r"[0-9a-f]{40}", source) and git("rev-parse", "HEAD") == source, "Unexpected checkout")
    value = version()
    with tempfile.TemporaryDirectory() as work:
        if sys.argv[1:] == ["plan"]:
            plan(value, source)
        elif sys.argv[1:] == ["verify-linux"]:
            files = collect(Path(work), ["linux"], source, value)
            shutil.copyfile(debian(files), Path(os.environ["RUNNER_TEMP"]) / "installer.deb")
        elif sys.argv[1:] == ["release"]:
            publish(Path(work), value, source)
        else:
            raise SystemExit("Expected plan, verify-linux or release")
