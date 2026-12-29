# syntax=docker/dockerfile:1
#
# SPCS auth e2e probe image.
#
# Stage 1 builds the `spcs_probe` binary from the workspace. Stage 2 is a slim
# runtime carrying just the binary + CA certificates. The image runs as a
# Snowpark Container Services job service; the probe authenticates using the
# platform-injected session token (no user) and runs a query.
#
# Build context is the repository root (see build.sh):
#   docker build -f tests/docker/spcs/Dockerfile -t <tag> .
#
# Built linux/arm64 to match the SPCS compute pool's ARM instance family
# (GEN_ARM_G1_2 in ci/account_setup.sql).

ARG RUST_VERSION=1.88
# Base images. The defaults pull from Docker Hub (GitHub Actions); a build on a
# host that reaches only an internal registry mirror passes mirror references.
ARG RUST_IMAGE=rust:${RUST_VERSION}-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

FROM ${RUST_IMAGE} AS builder

# "false" skips the apt installs below, for a base image that already carries
# the toolchain and a host with no apt mirror.
ARG INSTALL_APT_PACKAGES=true
# A sparse+https crates index URL that replaces crates.io; empty keeps crates.io.
ARG CARGO_MIRROR_INDEX=
# rustup download hosts for the toolchain components rust-toolchain.toml adds, and a protoc
# binary inside the build context (a path relative to it); empty keeps the public hosts
# (static.rust-lang.org, and the GitHub release proto_generator downloads).
ARG RUSTUP_DIST_SERVER=
ARG RUSTUP_UPDATE_ROOT=
ARG PROTOC_FILE=

# aws-lc-rs (rustls backend) needs a C toolchain + cmake; sf_core build.rs needs
# pkg-config/openssl headers.
RUN if [ "${INSTALL_APT_PACKAGES}" = "true" ]; then \
    apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    pkg-config \
    libssl-dev \
    cmake \
    clang \
    && rm -rf /var/lib/apt/lists/*; \
    fi

RUN if [ -n "${CARGO_MIRROR_INDEX}" ]; then \
    printf '[source.crates-io]\nreplace-with = "mirror"\n\n[source.mirror]\nregistry = "%s"\n' \
    "${CARGO_MIRROR_INDEX}" >> "${CARGO_HOME:-/usr/local/cargo}/config.toml"; \
    fi

WORKDIR /workdir
COPY . .

RUN [ -n "${RUSTUP_DIST_SERVER}" ] || unset RUSTUP_DIST_SERVER; \
    [ -n "${RUSTUP_UPDATE_ROOT}" ] || unset RUSTUP_UPDATE_ROOT; \
    if [ -n "${PROTOC_FILE}" ]; then \
    [ -x "/workdir/${PROTOC_FILE}" ] \
    || { echo "PROTOC_FILE /workdir/${PROTOC_FILE} is not an executable in the build context" >&2; exit 1; }; \
    export PROTOC="/workdir/${PROTOC_FILE}"; \
    fi; \
    cargo build --locked --release --package sf_core --bin spcs_probe \
    && cp target/release/spcs_probe /usr/local/bin/spcs_probe

FROM ${RUNTIME_IMAGE} AS runtime

ARG INSTALL_APT_PACKAGES=true

RUN if [ "${INSTALL_APT_PACKAGES}" = "true" ]; then \
    apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*; \
    fi

COPY --from=builder /usr/local/bin/spcs_probe /usr/local/bin/spcs_probe

ENTRYPOINT ["/usr/local/bin/spcs_probe"]
