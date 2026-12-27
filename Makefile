.PHONY: build-runtime test bench doc dist clean

build-runtime:
	gcc -std=c11 -O3 -march=native -fPIC -Wall -Wextra -Werror -Iruntime/include -c runtime/src/ail_runtime.c -o runtime/libailrt.o
	ar rcs runtime/libailrt.a runtime/libailrt.o

test: build-runtime
	python3 -m unittest discover -s tests -v

bench: build-runtime
	python3 benchmarks/run_benchmarks.py

doc:
	./bin/ail doc stdlib -o docs/stdlib --title "AIL Standard Library API Reference"

clean:
	rm -rf runtime/libailrt.o runtime/libailrt.a examples/*/target
