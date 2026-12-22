"""T2839: each variant's ProfileBuild.SOURCE_ID follows only that variant's inputs."""
from pathlib import Path
import os
import shutil
import tempfile
import unittest

import test_secure_connection_interop as interop

ROOT = Path(__file__).resolve().parents[2]
VARIANTS = ('debug', 'release', 'profile', 'optimized')
PROFILE_ONLY = ('profile', 'optimized')
BENCHMARKS = ('android-allocations', 'android-accessory', 'android-accessory-contract')
IGNORED = shutil.ignore_patterns('build', '.gradle', '.kotlin')


class AndroidProfileIdentityTest(unittest.TestCase):
    def test_t2839_benchmark_edits_change_only_profile_identities(self):
        with tempfile.TemporaryDirectory(prefix='blent-t2839-') as temporary:
            root = Path(temporary)
            shutil.copytree(ROOT / 'android', root / 'android', ignore=IGNORED)
            for name in BENCHMARKS:
                shutil.copytree(ROOT / 'scripts/benchmarks' / name, root / 'scripts/benchmarks' / name)
            original = self.identities(root, 'original')
            self.assertEqual(len(set(original.values())), len(VARIANTS), original)

            benchmark = next((root / 'scripts/benchmarks/android-allocations').rglob('*.kt'))
            benchmark.write_text(benchmark.read_text() + '\n// T2839 benchmark-only edit\n')
            edited = self.identities(root, 'benchmark-edit')
            for variant in VARIANTS:
                changed = edited[variant] != original[variant]
                self.assertEqual(changed, variant in PROFILE_ONLY,
                                 f'T2839 {variant} identity after a benchmark-only edit')

            production = next((root / 'android/app/src/main').rglob('*.kt'))
            production.write_text(production.read_text() + '\n// T2839 production edit\n')
            rebuilt = self.identities(root, 'production-edit')
            for variant in VARIANTS:
                self.assertNotEqual(rebuilt[variant], edited[variant],
                                    f'T2839 {variant} ignored a production edit')

            gradle = root / 'android/app/build.gradle.kts'
            gradle.write_text(gradle.read_text() + '\n// T2839 build-input edit\n')
            for variant, identity in self.identities(root, 'build-edit').items():
                self.assertNotEqual(identity, rebuilt[variant],
                                    f'T2839 {variant} ignored a build-input edit')

    def identities(self, root, phase):
        android = root / 'android'
        tasks = [f':app:generate{variant.capitalize()}ProfileIdentity' for variant in VARIANTS]
        interop.SecureConnectionInteropTest().command([
            str(ROOT / 'android/gradlew'), '-p', str(android), '--offline', '--no-daemon',
            '--console=plain', *tasks,
        ], dict(os.environ), root / (phase + '.log'))
        result = {}
        for variant in VARIANTS:
            task = f'generate{variant.capitalize()}ProfileIdentity'
            source = android / 'app/build/generated/kotlin' / task / 'com/blent/ProfileBuild.kt'
            identity = source.read_text().split('SOURCE_ID = "', 1)[1].split('"', 1)[0]
            self.assertTrue(identity.endswith(':' + variant), identity)
            result[variant] = identity
        return result


if __name__ == '__main__':
    unittest.main()
