"""Release tag resolution and same-release skip rules for nightly perf benches."""

import importlib.util
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location('release_tag', Path(__file__).resolve().parent / 'release_tag.py')
release_tag = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release_tag)


def clean_git_env():
    env = {key: value for key, value in os.environ.items() if not key.startswith('GIT_')}
    env.update(
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_CONFIG_NOSYSTEM='1',
        GIT_AUTHOR_NAME='test',
        GIT_AUTHOR_EMAIL='test@example.com',
        GIT_COMMITTER_NAME='test',
        GIT_COMMITTER_EMAIL='test@example.com',
    )
    return env


class ReleaseTagTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.repo = Path(folder.name) / 'repo'
        self.env = clean_git_env()
        self.git('init', '-q', '-b', 'main', str(self.repo), cwd=Path(folder.name))

    def git(self, *args, cwd=None):
        return subprocess.run(
            ['git', *args],
            cwd=cwd or self.repo,
            check=True,
            capture_output=True,
            text=True,
            env=self.env,
        ).stdout.strip()

    def commit(self, files, message):
        for rel, content in files.items():
            path = self.repo / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        self.git('add', *files.keys())
        self.git('commit', '-q', '-m', message)
        return self.git('rev-parse', 'HEAD')

    def test_highest_semver_wins_when_multiple_tags_share_a_commit(self):
        with patch.dict(os.environ, self.env, clear=True):
            self.commit({'Cargo.toml': '0.29.0\n'}, 'base')
            self.git('tag', 'v0.29.2')
            self.git('tag', 'v0.30.0')
            self.git('tag', 'v0.30.0-rc1')
            self.commit({'crates/lib.rs': '// change\n'}, 'next')
            self.assertEqual(release_tag.latest_release(cwd=self.repo), 'v0.30.0')
            self.assertEqual(release_tag.baseline_release(cwd=self.repo), 'v0.30.0')

    def test_finds_detached_release_metadata_commit_when_main_moved(self):
        with patch.dict(os.environ, self.env, clear=True):
            self.commit({'Cargo.toml': '0.29.0\n'}, 'release: v0.29.0 [skip ci]')
            self.git('tag', 'v0.29.0')
            tagged = self.commit({'crates/lib.rs': '// feature\n'}, 'feature')
            # Main moves ahead before release_sync.sh finishes.
            self.commit({'crates/other.rs': '// later\n'}, 'later on main')
            # release_sync.sh commits metadata on top of `tagged` and moves v0.30.0 there.
            self.git('checkout', '-q', '--detach', tagged)
            self.commit({'Cargo.toml': '0.30.0\n'}, 'release: v0.30.0 [skip ci]')
            self.git('tag', 'v0.30.0')
            self.git('checkout', '-q', 'main')
            self.commit({'Cargo.toml': '0.30.0\n'}, 'release: v0.30.0 [skip ci]')
            # `git describe` misses detached v0.30.0 and falls back to v0.29.0,
            # while release_tag selects v0.30.0.
            self.assertEqual(release_tag.latest_release(cwd=self.repo), 'v0.30.0')
            self.assertEqual(release_tag.baseline_release(cwd=self.repo), 'v0.30.0')
            # Historical revision before `tagged` must still resolve to v0.29.0.
            self.assertEqual(release_tag.latest_release('v0.29.0', cwd=self.repo), 'v0.29.0')

    def test_skips_when_head_is_the_release_tag_or_only_isolated_demo_bumped(self):
        with patch.dict(os.environ, self.env, clear=True):
            self.commit({'Cargo.toml': '0.30.0\n', 'apps/isolated-demo/Cargo.toml': '0.29.0\n'},
                        'release: v0.30.0 [skip ci]')
            self.git('tag', 'v0.30.0')
            self.assertTrue(release_tag.same_as_release('HEAD', 'v0.30.0', cwd=self.repo))
            self.assertIsNone(release_tag.baseline_release(cwd=self.repo))

            # publish.yml's bump_isolated_demo lands right after tagging.
            self.commit({'apps/isolated-demo/Cargo.toml': '0.30.0\n',
                         'apps/isolated-demo/Cargo.lock': '0.30.0\n'},
                        'chore: point isolated demo at v0.30.0')
            self.assertTrue(release_tag.same_as_release('HEAD', 'v0.30.0', cwd=self.repo))
            self.assertIsNone(release_tag.baseline_release(cwd=self.repo))

            # Any real change outside apps/isolated-demo/ resumes comparison.
            self.commit({'crates/cranpose-ui/src/lib.rs': '// change\n'}, 'ui change')
            self.assertFalse(release_tag.same_as_release('HEAD', 'v0.30.0', cwd=self.repo))
            self.assertEqual(release_tag.baseline_release(cwd=self.repo), 'v0.30.0')

    def test_skips_detached_release_when_main_has_identical_tree(self):
        with patch.dict(os.environ, self.env, clear=True):
            base = self.commit({'Cargo.toml': '0.29.0\n'}, 'base')
            self.git('checkout', '-q', '--detach', base)
            self.commit({'Cargo.toml': '0.30.0\n'}, 'release: v0.30.0 [skip ci]')
            self.git('tag', 'v0.30.0')
            self.git('checkout', '-q', 'main')
            self.commit({'Cargo.toml': '0.30.0\n'}, 'release: v0.30.0 [skip ci]')
            self.assertEqual(release_tag.latest_release(cwd=self.repo), 'v0.30.0')
            self.assertTrue(release_tag.same_as_release('HEAD', 'v0.30.0', cwd=self.repo))
            self.assertIsNone(release_tag.baseline_release(cwd=self.repo))


if __name__ == '__main__':
    unittest.main()
