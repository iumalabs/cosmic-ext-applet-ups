# Build environment, so that no development packages are needed on the desktop.
FROM docker.io/library/rust:1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends libxkbcommon-dev libwayland-dev pkg-config cmake \
 && rm -rf /var/lib/apt/lists/* \
 && rustup component add clippy rustfmt
