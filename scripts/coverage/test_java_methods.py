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
        methods = [dict(file=str(path), owner='A', name=name, line=line, signature=signature, covered=1, total=1)
                   for name, line, signature in [('<init>', 2, '(I)V'), ('callback', 5, '()Ljava/lang/Runnable;')]]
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

    def test_t2074_only_direct_constructor_owns_instance_initializers(self):
        path = Path('A.java')
        source = """class A {
  static int shared = 1;
  int number = 2;
  { number++; }
  A(int number) { super(); }
  A() { /* delegate */ this(1); }
}"""
        functions = [asdict(f) for f in file_functions(path, source, 'java')]
        direct = dict(file=str(path), owner='A', name='<init>', signature='(I)V', covered=1, total=3)
        delegate = dict(file=str(path), owner='A', name='<init>', signature='()V', line=6, covered=1, total=1)
        for initializer in (3, 4):
            with self.subTest(initializer=initializer):
                methods = [delegate, dict(direct, line=initializer)]
                rows = collect({'functions': functions}, {}, (methods, {}), [])
                self.assertEqual([row['variants'] for row in rows], [[methods[1]], [delegate]])
                self.assertEqual([row['passes'] for row in rows], [False, True])
        with self.assertRaisesRegex(ValueError, 'exactly one source owner'):
            collect({'functions': functions}, {}, ([dict(direct, line=2)], {}), [])

    def test_t2074_shared_initializer_requires_exact_class_and_descriptor(self):
        path = Path('A.java')
        source = """class A {
  int number = 2;
  A(int n) { number = n; }
  A(long n) { number = (int) n; }
}"""
        functions = [asdict(f) for f in file_functions(path, source, 'java')]
        native = dict(file=str(path), owner='A', name='<init>', signature='(I)V', line=2, covered=2, total=2)
        rows = collect({'functions': functions}, {}, ([native], {}), [])
        self.assertEqual([row['passes'] for row in rows], [True, False])
        for overrides in ({'owner': 'A$Nested'}, {'signature': '(D)V'}):
            with self.subTest(overrides=overrides), self.assertRaisesRegex(ValueError, 'exactly one'):
                collect({'functions': functions}, {}, ([dict(native, **overrides)], {}), [])
        with self.assertRaisesRegex(ValueError, 'exactly one'):
            collect({'functions': functions + [functions[0]]}, {}, ([native], {}), [])

    def test_t2074_foreign_constructor_cannot_claim_unique_instance_initializer(self):
        path = Path('Outer.java')
        source = """package app;
import android.util.Size;
class Outer {
  static class Inner {
    int value = 2;
    Inner(Size size) { value++; }
  }
}"""
        functions = [asdict(f) for f in file_functions(path, source, 'java')]
        native = dict(file=str(path), owner='app/Outer$Inner', signature='(Landroid/util/Size;)V',
                      name='<init>', line=5, covered=2, total=2)
        self.assertTrue(collect({'functions': functions}, {}, ([native], {}), [])[0]['passes'])
        for overrides in ({'owner': 'app/Outer'}, {'signature': '(Lother/Size;)V'}):
            with self.subTest(overrides=overrides), self.assertRaisesRegex(ValueError, 'exactly one'):
                collect({'functions': functions}, {}, ([dict(native, **overrides)], {}), [])

    def test_t2074_unresolved_types_keep_unique_declaration_counters(self):
        path = Path('A.java')
        source = """class A {
  Object value = null;
  A(String s) { value = s; }
  A(java.util.List<String> values) { value = values; }
  enum Other {
    ONE("one");
    Other(String value) {}
  }
}"""
        functions = [asdict(f) for f in file_functions(path, source, 'java')]
        signatures = [(3, 'A', '(Ljava/lang/String;)V'), (4, 'A', '(Ljava/util/List;)V'),
                      (7, 'A$Other', '(Ljava/lang/String;ILjava/lang/String;)V')]
        native = [dict(file=str(path), owner=owner, name='<init>', signature=signature, line=line, covered=1, total=1)
                  for line, owner, signature in signatures]
        self.assertTrue(all(row['passes'] for row in collect({'functions': functions}, {}, (native, {}), [])))
        with self.assertRaisesRegex(ValueError, 'exactly one'):
            collect({'functions': functions}, {}, ([dict(native[0], line=2)], {}), [])

    def test_t2074_shadowed_import_cannot_credit_outer_initializer(self):
        path = Path('A.java')
        source = """import android.util.Size;
class A {
  Object value = null;
  static class Size {}
  A(Size s) { value = s; }
}"""
        functions = [asdict(f) for f in file_functions(path, source, 'java')]
        native = dict(file=str(path), owner='A', name='<init>', signature='(Landroid/util/Size;)V',
                      line=3, covered=1, total=1)
        with self.assertRaisesRegex(ValueError, 'exactly one'):
            collect({'functions': functions}, {}, ([native], {}), [])
        local = dict(native, signature='(LA$Size;)V')
        self.assertTrue(collect({'functions': functions}, {}, ([local], {}), [])[0]['passes'])
