# Proto Generator

A Rust tool for generating protobuf interface files in the language of choice.

Available generators: `rust`, `python`, `java`, `json`, `csharp`, `go`.

## Usage

```
cargo run --bin proto_generator -- --generator <generator_name> -i <path_to_proto> -o <output_dir>
```

### Rust

Generated automatically during `cargo build` via `sf_core/build.rs` (invoked as a library, not the CLI). To run manually:

```
cargo run --bin proto_generator -- --generator rust \
  --input protobuf/database_driver_v1.proto \
  --output sf_core/src/protobuf_gen/
```

### Python

Generated automatically during `hatch build` / `pip install` via `python/hatch_build.py`. To run manually:

```
cargo run --bin proto_generator -- --generator python \
  --input protobuf/database_driver_v1.proto \
  --output python/src/snowflake/connector/_internal/protobuf_gen/
```

### Java

Generated automatically during `./gradlew build` via the `generateProtobuf` Gradle task. To run manually:

```
cargo run --bin proto_generator -- --generator java \
  --input protobuf/database_driver_v1.proto \
  --output jdbc/src/main/java/
```

### JSON

```
cargo run --bin proto_generator -- --generator json \
  --input protobuf/database_driver_v1.proto \
  --output <output_dir>
```

### Go

The output in `gosnowflake/internal/corepb/` is committed: a Go module cannot
generate code when an application builds it. `scripts/generate_go_protobuf.sh`
builds `protoc-gen-go` at the version `gosnowflake/go.mod` pins, runs the
generator, and formats the result with `gofmt`. The `generate-go-protobuf`
pre-commit hook runs it, and the pre-commit workflow runs it with `--check`.
Hand-written `*_test.go` files in the package are kept and are not compared.
To run the generator by hand:

```
cargo run --bin proto_generator -- --generator go \
  --input protobuf/database_driver_v1.proto \
  --output gosnowflake/internal/corepb/ \
  --option protoc_gen_go=<path to protoc-gen-go>
```

### dotnet

```
cargo run --bin proto_generator -- --generator csharp \
 --input protobuf/database_driver_v1.proto \ 
 --output dotnet/src/Snowflake.Data.Proto/    
```
