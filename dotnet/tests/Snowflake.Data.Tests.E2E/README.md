# Snowflake.Data.Tests.E2E

Live Snowflake tests. CI runs this project against both drivers:

- **Old driver** (blocking): `SNOWFLAKE_DOTNET_USE_OLD_DRIVER=1`
- **New driver** (blocking): requires `sf_core`

## Adding tests

1. Create a test class extending `LiveE2ETestBase`, or `IClassFixture<ITFixture>` (the assembly fixture routes connections through `TestConnectionFactory`). HTTP-mocked tests use `E2ETestBase` in `.Tests.Wiremock` with `Category=Wiremock`.
2. Use `[SnowflakeFact]` / `[SnowflakeTheory]`.
3. Open connections through `Fixture.Factory` so old/new switching stays in one place.

```csharp
namespace Snowflake.Data.Tests.E2E;

public sealed class MyTest : LiveE2ETestBase
{
    public MyTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output) { }

    [SnowflakeFact]
    public void ShouldDoSomething()
    {
        using var connection = Fixture.Factory.Create(Output);
        connection.Open();
    }
}
```

HTTP-mocked tests belong in `Snowflake.Data.Tests.Wiremock`.

## Result getter tests: three axes

A result getter test runs on three independent axes. Each axis comes from the environment of the run, not from the test:

| Axis | Values | Set by | CI job |
| --- | --- | --- | --- |
| Driver | new, old | `SNOWFLAKE_DOTNET_USE_OLD_DRIVER=1` selects the old driver | `e2e` mode (new), `e2e_old` mode (old) |
| Result format | `ARROW` (default), `JSON` | `QUERY_RESULT_FORMAT` | the `Run E2E tests (JSON)` step of both modes runs `-trait "Category=Conversion"` with `JSON` on net11.0 Ubuntu |
| Old-conversions flag | off, on | the test class: `OldConversionsFlag.Enable()` | both copies run in every job |

- Tests that need a result format use the `QUERY_RESULT_FORMAT` lane and do not run
  `ALTER SESSION SET DOTNET_QUERY_RESULT_FORMAT` themselves. `TestConnectionFactory` sends the lane's format with the new
  driver and sets it after `Open` for the old driver. Assertions that depend on the format branch on
  `ResultFormatLane.IsJson`.
- The new driver reads `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS` from the process environment when it builds a result.
  The test assembly clears it at start, so every test class runs with it off unless it asks otherwise. The old driver
  ignores it.

### Class patterns

- Gherkin-scenario classes (`IntTest`, `NumberTest`, with `// Scenario:` comments) run with the flag off and assert the
  scenario. The old driver is skipped when its output for the current `QUERY_RESULT_FORMAT` differs from the scenario. A
  scenario class whose type has an old-conversions mode also has a flag-on copy built the same way as the getter-matrix
  copies below, as `BooleanTest` and `BooleanOldConversionsTest` do.
- Getter-matrix classes exist in two copies that share an abstract base:
  - The default copy runs with the flag off.
  - The `*OldConversionsTest` copy holds `OldConversionsFlag.Enable()` for the life of the class and sits in
    `OldConversionsCollection`, which disables parallelization because the variable is process-wide.

  Both drivers run the `*OldConversionsTest` copy, and nothing in it is skipped for the old driver. In
  `FixedGetterMatrixTest` the default copy is skipped on the old driver, which has no default conversions. In
  `NumberOverflowAsStringTest` both copies run on the old driver: the base branches on the lane, and an assertion that
  holds only for one driver names its behavior difference with `BehaviorDifference.NewDriverOnly` or `OldDriverOnly`.
