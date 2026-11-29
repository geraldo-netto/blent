"""T1856: a missing Java class or callback must fail the normal Android gate."""
from dataclasses import asdict
from pathlib import Path
import unittest

from inventory import coverage_source, file_functions
from report import collect


class JavaMethodTest(unittest.TestCase):
    def test_t1856_constructor_initializers_and_callbacks_need_distinct_counters(self):
        path = Path('android/app/src/main/java/A.java')
        source = """class A {
  int number = 1;
  A(int n) { number = n; }
  Runnable callback() {
    return () -> number++;
  }
}"""
        self.assertTrue(coverage_source(path))
        functions = list(file_functions(path, source, 'java'))
        self.assertEqual([f.name for f in functions], ['<init>', 'callback', '<lambda>'])
        manifest = {'functions': [asdict(f) for f in functions]}
        methods = [dict(file=str(path), name=name, line=line, covered=1, total=1)
                   for name, line in [('<init>', 2), ('callback', 5)]]
        rows = collect(manifest, {}, (methods, {str(path): {5: 1}}), [])
        self.assertEqual([row['passes'] for row in rows], [True, True, False])
        methods.append(dict(file=str(path), name='lambda$callback$0', line=5, covered=1, total=1))
        self.assertTrue(all(r['passes'] for r in collect(manifest, {}, (methods, {}), [])))
        self.assertFalse(any(r['passes'] for r in collect(manifest, {}, ([], {}), [])))

    def test_t1856_unknown_java_method_cannot_disappear_from_an_existing_class(self):
        p = Path('A.java')
        methods = [asdict(f) for f in file_functions(p, 'class A { void step() {} }', 'java')]
        native = [dict(file=str(p), name='different', line=1, covered=0, total=1)]
        with self.assertRaisesRegex(ValueError, 'exactly one source owner'):
            collect({'functions': methods}, {}, (native, {}), [])
