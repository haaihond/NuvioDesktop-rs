"""Offline release checks. No GitHub writes or real accounts."""
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("beta", ROOT / ".github/scripts/publish-beta.py")
beta = importlib.util.module_from_spec(spec)
spec.loader.exec_module(beta)
SHA = "a" * 40


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        old = Path.cwd()
        self.addCleanup(os.chdir, old)
        os.chdir(ROOT)
        self.value = beta.version()
        self.tag = "v" + self.value
        self.work = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.api = self.enterContext(patch.object(beta, "api"))
        self.enterContext(patch.dict(os.environ, GITHUB_RUN_ID="11", GITHUB_EVENT_NAME="workflow_dispatch",
                                     GITHUB_OUTPUT=str(self.work / "outputs"), MODE="dry-run", TARGET="all",
                                     GITHUB_STEP_SUMMARY=str(self.work / "summary"),
                                     HAS_TRAKT="true", HAS_SIMKL="true", HAS_TMDB="false",
                                     HAS_MDBLIST="false", HAS_RATINGS="true", HAS_PREMIUMIZE="false"))

    def test_bump_updates_both_files_and_checks_before_writing(self):
        manifest = self.work / "Cargo.toml"
        lock = self.work / "Cargo.lock"
        package = 'name = "nuvio-gpui"\nversion = "1.2.3-beta.9"\n'
        manifest.write_text("[package]\n" + package)
        lock.write_text("[[package]]\n" + package)
        with patch.object(beta, "DESKTOP", self.work):
            beta.bump()
            self.assertEqual(beta.version(), "1.2.3-beta.10")
            before = manifest.read_bytes()
            lock.write_text("[[package]]\n" + package)
            with self.assertRaises(SystemExit):
                beta.bump()
            self.assertEqual(manifest.read_bytes(), before)

    def test_requires_confirmation_and_all_platforms(self):
        for mode, target, confirmation, event in [
            ("publish", "all", "", "workflow_dispatch"),
            ("publish", "linux", self.tag, "workflow_dispatch"),
            ("publish", "all", "Publish beta " + self.tag + " extra", "push"),
            ("draft", "macos", "", "workflow_dispatch"),
            ("build-only", "all", "Publish beta " + self.tag, "push"),
        ]:
            with self.subTest(mode=mode, target=target), self.assertRaises(SystemExit):
                beta.validate_request(mode, target, confirmation, event, self.tag)
        beta.validate_request("publish", "all", "Publish beta " + self.tag, "push", self.tag)
        beta.validate_request("publish", "all", self.tag, "workflow_dispatch", self.tag)
        beta.validate_request("build-only", "windows", "", "workflow_dispatch", self.tag)

    def test_preview_includes_every_file_and_never_writes_to_github(self):
        self.api.return_value = []
        with patch.object(beta, "git", side_effect=["v0.0.1-beta.1", "Changes"]):
            beta.plan(self.value, SHA)
        self.api.assert_called_once_with("git/matching-refs/tags/" + self.tag)
        preview = (self.work / "summary").read_text()
        self.assertIn("Trakt — configured", preview)
        self.assertIn("Premiumize — unset", preview)
        for artifacts in beta.PLATFORMS.values():
            for names in artifacts.values():
                for name in names:
                    self.assertIn("/" + self.tag + "/" + name.format(self.value), preview)

    def test_existing_tag_and_mismatched_draft_are_rejected(self):
        self.api.return_value = [{"ref": "refs/tags/" + self.tag, "object": {"sha": SHA}}]
        for source in (None, "b" * 40):
            with self.assertRaises(SystemExit):
                beta.ensure_untagged(self.tag, source)
        beta.ensure_untagged(self.tag, SHA)
        self.api.return_value = [dict(tag_name=self.tag, draft=True, prerelease=True, target_commitish="main")]
        with self.assertRaises(SystemExit):
            beta.get_draft(self.value, SHA)

    def test_requires_successful_push_ci_at_same_commit(self):
        run = dict(path=".github/workflows/run-tests.yml", event="push", head_branch="main", head_sha=SHA,
                   head_repository={"full_name": beta.REPO}, status="completed", conclusion="success")
        self.api.return_value = {"workflow_runs": [run]}
        beta.validate_ci(SHA)
        for change in (dict(head_sha="b"*40), dict(event="pull_request"), dict(conclusion="cancelled")):
            self.api.return_value = {"workflow_runs": [dict(run, **change)]}
            with self.assertRaises(SystemExit):
                beta.validate_ci(SHA)

    def test_reject_foreign_run_and_missing_artifacts(self):
        run = dict(head_sha=SHA, head_branch="main", head_repository={"full_name": beta.REPO},
                   path=".github/workflows/linux-native.yml", event="workflow_dispatch")
        self.api.return_value = run
        with self.assertRaisesRegex(SystemExit, "origin"):
            beta.collect(self.work, ["linux"], SHA, self.value)
        run["path"] = ".github/workflows/desktop-release.yml"
        entry = dict(name="linux-amd64-all-account-dist-" + SHA, expired=False)
        for artifacts in ([], [dict(entry, expired=True)]):
            self.api.side_effect = [run, {"artifacts": artifacts}]
            with self.assertRaisesRegex(SystemExit, "linux-amd64-all"):
                beta.collect(self.work, ["linux"], SHA, self.value)

    def test_rerun_uses_the_newest_artifact(self):
        entries = [dict(id=i, name="title", expired=i == 9, digest="sha256:0") for i in (3, 7, 5, 9)]
        with patch.object(beta.subprocess, "run") as run, self.assertRaisesRegex(SystemExit, "digest"):
            beta.unpack(self.work, entries, "title", [], self.value)
        self.assertIn("/artifacts/7/zip", run.call_args.args[0][2])

    def test_draft_then_publish_same_verified_files(self):
        packages = []
        for platform in beta.PLATFORMS.values():
            for templates in platform.values():
                for template in templates:
                    f = self.work / template.format(self.value)
                    f.write_bytes(b"fixture")
                    packages.append(f)
        draft = dict(id=14, tag_name=self.tag, prerelease=True, draft=True, target_commitish=SHA,
                     assets=[], body="Reviewed notes", html_url="https://example.invalid/")
        uploaded = []
        published = []
        lost = [beta.subprocess.CalledProcessError(1, "gh")]

        def api(path, *args):
            if path == "releases/14" and "PATCH" in args:
                self.assertEqual(len(uploaded), 10)
                if lost:
                    raise lost.pop()
                published.append(path)
                return dict(draft, draft=False)
            if path == "releases/14":
                return draft
            if path == "releases?per_page=100":
                return [draft]
            if path == "git/ref/tags/" + self.tag:
                return {"object": {"sha": SHA}}
            self.assertTrue(path.startswith("git/matching-refs/"))
            return []

        real_run = beta.subprocess.run

        def upload(command, **kwargs):
            if command[:3] != ["gh", "release", "upload"]:
                return real_run(command, **kwargs)
            file = command[4]
            uploaded.append(file.name)
            draft["assets"].append(dict(name=file.name, state="uploaded", size=file.stat().st_size,
                                        digest="sha256:" + beta.checksum(file)))

        self.api.side_effect = api
        self.enterContext(patch.object(beta, "validate_ci"))
        self.enterContext(patch.object(beta.time, "sleep"))
        self.enterContext(patch.object(beta, "collect", return_value=packages))
        self.enterContext(patch.object(beta.subprocess, "run", side_effect=upload))
        os.environ.update(RELEASE_TAG=self.tag, VERIFIED_DEB=beta.checksum(beta.debian(packages)))
        for mode in ("draft", "publish"):
            base = self.work / mode
            base.mkdir()
            os.environ["MODE"] = mode
            beta.publish(base, self.value, SHA)
            self.assertEqual(len(uploaded), 10)
            self.assertEqual(len(published), int(mode == "publish"))
            inventory = json.loads((base / "release/gpui-release.json").read_text())
            self.assertEqual(inventory["source_commit"], SHA)
            self.assertEqual(len(inventory["artifacts"]), 8)


if __name__ == "__main__":
    unittest.main()
