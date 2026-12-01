# .NET WIF Artifact Builder

This local-only image builds the linux/amd64 .NET artifact used by the WIF
end-to-end runner. It contains what the .NET e2e project and `sf_core` need to
build that artifact. The repository is bind-mounted at runtime; it is not baked
into the image.

## Building

```bash
./tests/docker/wif-dotnet/build.sh
```

`PLATFORM` defaults to `linux/amd64`, and `IMAGE_TAG` defaults to
`ud-wif-dotnet-local:latest`.

`tests/auth/run_wif_local.sh dotnet` builds this image and the artifact automatically
unless `--skip-build` is passed.

Jenkins does not use this image. CI builds the .NET artifact with the
Artifactory image named by `E2E_DOCKER_IMAGE`, which carries the Rust toolchain
and the .NET SDK. The WIF VMs run that artifact in a public .NET runtime image.
