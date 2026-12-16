FROM rust:1.100-bookworm AS builder

RUN rustup toolchain install 1.100.1 --profile minimal \
    && rustup default 1.100.1

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libgtk-3-dev \
        libappindicator3-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        ffmpeg \
        libappindicator3-1 \
        libgtk-3-0 \
        mpv \
    && useradd --create-home --shell /usr/sbin/nologin radio-slate \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/radio-slate /usr/local/bin/radio-slate

USER radio-slate

ENTRYPOINT ["/usr/local/bin/radio-slate"]
