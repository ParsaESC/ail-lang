# AIL v2 — Python-free. Builds ailc-rs with rustc (zero cargo), ships the
# compiler plus runtime/stdlib in the share/ail layout it auto-discovers.
FROM rust:1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . /src
RUN sh ailc-rs/build.sh

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/ailc-rs/target/ailc-rs /usr/local/bin/ailc-rs
COPY runtime /usr/local/share/ail/runtime
COPY stdlib /usr/local/share/ail/stdlib
COPY AIL_SPEC_MINI.md /usr/local/share/ail/AIL_SPEC_MINI.md
ENV AIL_RUNTIME_DIR=/usr/local/share/ail/runtime
CMD ["ailc-rs", "--version"]
