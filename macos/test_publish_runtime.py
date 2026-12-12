import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import unittest

from publish_runtime import publish


class RuntimePublication(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.runtime = self.root / 'MacOSRuntime'
        self.reader = self.runtime / 'Payload/DamageCollector'
        self.reader.parent.mkdir(parents=True)
        self.reader.write_bytes(b'old')
        self.reader.chmod(0o755)
        self.staging = self.root / '.runtime.test'
        self.candidate = self.staging / self.runtime.name
        shutil.copytree(self.runtime, self.candidate)

    def test_first_build_publishes_the_complete_tree(self):
        shutil.rmtree(self.runtime)
        publish(self.staging)
        self.assertEqual(self.reader.read_bytes(), b'old')
        self.assertTrue(os.access(self.reader, os.X_OK))

    def test_identical_build_keeps_all_watched_timestamps(self):
        paths = [self.runtime, self.reader.parent, self.reader]
        for path in paths:
            os.utime(path, (100, 100))
        publish(self.staging)
        for path in paths:
            self.assertEqual(path.stat().st_mtime, 100)

    def test_equal_size_and_mtime_do_not_hide_content_changes(self):
        replacement = self.candidate / 'Payload/DamageCollector'
        replacement.write_bytes(b'new')
        shutil.copystat(self.reader, replacement)
        os.utime(self.runtime, (100, 100))
        publish(self.staging)
        self.assertEqual(self.reader.read_bytes(), b'new')
        self.assertGreater(self.runtime.stat().st_mtime, 100)

    def test_new_resource_is_published(self):
        (self.candidate / 'operators.json').write_text('{}')
        publish(self.staging)
        self.assertEqual((self.runtime / 'operators.json').read_text(), '{}')

    def test_stale_nested_resource_is_removed(self):
        stale = self.reader.parent / 'obsolete'
        stale.touch()
        publish(self.staging)
        self.assertFalse(stale.exists())

    def test_executable_mode_is_restored(self):
        self.reader.chmod(0o644)
        publish(self.staging)
        self.assertTrue(os.access(self.reader, os.X_OK))

    def test_directory_replaces_an_obsolete_file(self):
        shutil.rmtree(self.reader.parent)
        self.reader.parent.touch()
        publish(self.staging)
        self.assertEqual(self.reader.read_bytes(), b'old')

    def test_symlink_is_replaced_without_writing_through_it(self):
        outside = self.root / 'outside'
        self.reader.rename(outside)
        self.reader.symlink_to(outside)
        publish(self.staging)
        self.assertFalse(self.reader.is_symlink())
        self.assertEqual(outside.read_bytes(), b'old')

    def test_failed_rename_restores_prior_runtime(self):
        # A non-empty destination prevents the first rename; publication must stop.
        previous = self.staging / 'previous'
        previous.mkdir()
        (previous / 'file').touch()
        self.reader.write_bytes(b'prior')
        with self.assertRaises(OSError):
            publish(self.staging)
        self.assertEqual(self.reader.read_bytes(), b'prior')

    def test_missing_candidate_preserves_prior_runtime(self):
        shutil.rmtree(self.candidate)
        with self.assertRaises(FileNotFoundError):
            publish(self.staging)
        self.assertEqual(self.reader.read_bytes(), b'old')


if __name__ == '__main__':
    unittest.main()
