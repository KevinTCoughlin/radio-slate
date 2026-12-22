FROM rust:1.100-bookworm AS development

RUN rustup toolchain install 1.100.1 --profile minimal \
    && rustup default 1.100.1 \
    && rustup component add rustfmt clippy

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libgtk-3-dev \
        libayatana-appindicator3-dev \
        libfontconfig-dev \
        libxkbcommon-x11-dev \
        desktop-file-utils dbus-daemon mesa-vulkan-drivers xauth xdotool xvfb shellcheck \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

FROM development AS builder
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src ./src
COPY assets ./assets
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        ffmpeg \
        libayatana-appindicator3-1 \
        libgtk-3-0 \
        mpv \
    && useradd --create-home --uid 1000 --shell /usr/sbin/nologin radio-slate \
    && find / -xdev -perm /6000 -type f -exec chmod a-s {} + \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/radio-slate /usr/local/bin/radio-slate

USER radio-slate

ENTRYPOINT ["/usr/local/bin/radio-slate"]
