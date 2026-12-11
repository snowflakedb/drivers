{ pkgs ? import <nixpkgs> {
    overlays = [
      (import (fetchTarball {
        url = "https://github.com/oxalica/rust-overlay/archive/master.tar.gz";
      }))
    ];
  }
}:

let
  rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
in
pkgs.mkShell {
  nativeBuildInputs = [
    rustToolchain
    pkgs.pkg-config
    pkgs.cmake
    pkgs.go
    pkgs.perl
    pkgs.protobuf_32
    pkgs.python313
    pkgs.uv
  ];

  buildInputs = [
    pkgs.openssl
    pkgs.unixodbc
    pkgs.zlib
  ];

  # aws-lc-fips-sys (cargo clippy --all-features) fails under -Werror with newer gcc/glibc.
  CFLAGS = "-Wno-error=discarded-qualifiers -Wno-error=stringop-overflow";

  shellHook = ''
    if [ ! -d "python/.venv" ] || [ ! -f "python/.venv/bin/activate" ]; then
      uv venv "python/.venv" --python python3.13
    fi
    source "python/.venv/bin/activate"
    # hatch otherwise creates new envs with its own interpreter, which cannot install
    # packages built against this shell's python (e.g. gevent).
    export HATCH_PYTHON="$(command -v python)"
  '';
}
