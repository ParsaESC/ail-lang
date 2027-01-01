# AIL v2 Makefile — Python-free. Compiler is ailc-rs (Rust, zero external
# crates, plain rustc); tests are the tests-rs suites.
.PHONY: build test verify bench doc clean

build:
	sh ailc-rs/build.sh

test: build
	sh tests-rs/check_honesty.sh
	sh tests-rs/check_toolchain.sh
	sh tests-rs/run_cases.sh
	sh tests-rs/check_registry.sh
	sh tests-rs/check_wasi.sh
	sh tests-rs/check_playground_wasi.sh
	sh tests-rs/check_wasmtime.sh

verify: build
	./ailc-rs/target/ailc-rs verify examples/01_hello_world/main.ail

bench: build
	./ailc-rs/target/ailc-rs bench --check examples/01_hello_world/main.ail 100

doc: build
	./ailc-rs/target/ailc-rs doc stdlib -o docs/stdlib --title "AIL Standard Library API Reference"

clean:
	rm -rf ailc-rs/target examples/*/target
