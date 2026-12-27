FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    gcc libc6-dev make python3 python3-numpy nodejs ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /opt/ail
COPY . /opt/ail
RUN make build-runtime && chmod +x /opt/ail/bin/ail
ENV PATH="/opt/ail/bin:${PATH}"
CMD ["ail", "info"]
