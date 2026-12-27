"""End-to-end verification tests for all 5 external extension paths (Requirement 7)."""
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.codegen import default_backend_registry
from ailc.macros import default_macro_registry
from ailc.mir import default_pass_registry
from ailc.pipeline import CompilerPipeline
from ailc.pkg import add_dependency, create_project, dependency_search_paths, publish_package

ROOT = Path(__file__).resolve().parent.parent


def _load_module(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, str(path))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class TestExternalExtensions(unittest.TestCase):
    def test_1_external_compiler_pass(self):
        mod = _load_module(ROOT / "extensions/example_pass/strength_reduce.py", "strength_reduce")
        passes = default_pass_registry()
        passes.register(mod.StrengthReduceMul2Pass())
        pipe = CompilerPipeline(pass_registry=passes)
        src = 'fn dbl(x: i64) -> i64 { return x * 2; }\nfn main() -> i64 { assert_eq(dbl(21), 42); return 0; }\n'
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "ext_pass"
            res = pipe.compile_source(src, "ext_pass.ail", output_path=exe)
            self.assertEqual(res.mir.pass_stats["ext-strength-reduce-mul2"], 1)
            self.assertEqual(subprocess.run([str(exe)]).returncode, 0)

    def test_2_external_codegen_backend(self):
        mod = _load_module(ROOT / "extensions/example_backend/js_backend.py", "js_backend")
        backends = default_backend_registry()
        backends.register(mod.JavaScriptBackend())
        pipe = CompilerPipeline(backend_registry=backends)
        src = 'pub fn add_scaled(a: i64, b: i64) -> i64 { let s = a + b; return s * 10; }\n'
        with tempfile.TemporaryDirectory() as td:
            js_path = Path(td) / "out.js"
            pipe.compile_source(src, "ext_be.ail", target="js", output_path=js_path)
            out = subprocess.check_output(
                ["node", "-e", f"const m = require({repr(str(js_path))}); console.log(m.add_scaled(3, 4));"],
                text=True,
            ).strip()
            self.assertEqual(out, "70")

    def test_3_external_derive_macro(self):
        mod = _load_module(ROOT / "extensions/example_macro/field_count_macro.py", "field_count_macro")
        macros = default_macro_registry()
        macros.register(mod.FieldCountMacro())
        pipe = CompilerPipeline(macro_registry=macros)
        src = '''
        @derive(FieldCount)
        struct Config {
            host: str,
            port: i64,
            tls: bool,
        }
        fn main() -> i64 {
            let c = Config { host: "localhost", port: 8080, tls: true };
            assert_eq(c.field_count(), 3);
            return 0;
        }
        '''
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "ext_macro"
            pipe.compile_source(src, "ext_macro.ail", output_path=exe)
            self.assertEqual(subprocess.run([str(exe)]).returncode, 0)

    def test_4_external_stdlib_module(self):
        pipe = CompilerPipeline(search_paths=[ROOT / "extensions/example_stdlib"])
        src = '''
        use stats;
        fn main() -> i64 {
            let m = stats_mean3(2.0, 4.0, 6.0);
            let v = stats_var3(2.0, 4.0, 6.0);
            assert_near(m, 4.0, 1e-9);
            assert_near(v, 2.6666666667, 1e-6);
            return 0;
        }
        '''
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "ext_std"
            pipe.compile_source(src, "ext_std.ail", output_path=exe)
            self.assertEqual(subprocess.run([str(exe)]).returncode, 0)

    def test_5_external_package_publish_and_consume(self):
        with tempfile.TemporaryDirectory() as td:
            reg = Path(td) / "registry"
            meta = publish_package(ROOT / "extensions/example_package/mathkit", registry_dir=reg)
            self.assertEqual(meta["name"], "mathkit")

            app_dir = Path(td) / "consumer_app"
            create_project(app_dir, "consumer_app")
            add_dependency(app_dir, "mathkit", registry_dir=reg)
            (app_dir / "src" / "main.ail").write_text(
                'use mathkit::lib;\nfn main() -> i64 {\n    assert_eq(mathkit_cube(4), 64);\n    return 0;\n}\n',
                encoding="utf-8",
            )
            pipe = CompilerPipeline(search_paths=dependency_search_paths(app_dir))
            exe = app_dir / "target" / "consumer_app"
            pipe.compile_source((app_dir / "src" / "main.ail").read_text(), "main.ail", output_path=exe)
            self.assertEqual(subprocess.run([str(exe)]).returncode, 0)


if __name__ == "__main__":
    unittest.main()
