FROM rust:1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . /src
RUN sh ailc-rs/build.sh

FROM debian:bookworm-slim
# gcc/libc6-dev stay: ail_build / ail_run compile emitted C11 at runtime.
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 ail \
    && mkdir -p /workspace && chown ail:ail /workspace
COPY --from=build /src/ailc-rs/target/ailc-rs /usr/local/bin/ailc-rs
COPY runtime /usr/local/share/ail/runtime
COPY stdlib /usr/local/share/ail/stdlib
COPY AIL_SPEC_MINI.md /usr/local/share/ail/AIL_SPEC_MINI.md
ENV AIL_RUNTIME_DIR=/usr/local/share/ail/runtime HOME=/home/ail
LABEL io.modelcontextprotocol.server.name="io.github.ParsaESC/ail-lang" \
      org.opencontainers.image.source="https://github.com/ParsaESC/ail-lang" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="2.0.1"
USER ail
WORKDIR /workspace
# `docker run -i ghcr.io/parsaesc/ail-lang:2.0.1` = MCP stdio server.
# `docker run ghcr.io/parsaesc/ail-lang:2.0.1 --version` still works.
ENTRYPOINT ["ailc-rs"]
CMD ["mcp"]
