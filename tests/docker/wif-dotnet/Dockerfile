FROM rockylinux:8

# perl-Time-Piece, perl-IPC-Cmd and perl-Data-Dumper are required by
# openssl-src's Configure for the vendored-openssl build; unzip extracts the
# protoc release the sf_core build script downloads. The artifact is built on
# the same rockylinux:8 base as the sf_core lane so libsf_core.so runs in the
# public .NET runtime image on the WIF VMs.
RUN dnf install -y \
    gcc \
    gcc-c++ \
    make \
    cmake \
    git \
    jq \
    unzip \
    perl \
    perl-Time-Piece \
    perl-IPC-Cmd \
    perl-Data-Dumper \
    dotnet-sdk-10.0 \
  && dnf clean all

ENV RUSTUP_HOME=/root/.rustup \
    CARGO_HOME=/root/.cargo \
    DOTNET_NOLOGO=1 \
    DOTNET_CLI_TELEMETRY_OPTOUT=1 \
    PATH=/root/.cargo/bin:$PATH

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
  | sh -s -- -y --profile minimal --default-toolchain none
