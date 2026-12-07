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

## Result getter tests and the old-conversions flag

The new driver reads `SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS` from the process environment when it builds a result.
The test assembly clears it at start, so every test class runs with it off unless it asks otherwise.

- Gherkin-scenario classes run with the flag off and assert the scenario. The old driver is skipped when its output for the
  current `QUERY_RESULT_FORMAT` differs from the scenario.
- Getter-matrix classes exist in two copies that share an abstract base. The default copy runs with the flag off and is
  skipped on the old driver. The `*OldConversionsTest` copy holds `OldConversionsFlag.Enable()` for the life of the class
  and sits in `OldConversionsCollection`, which disables parallelization because the variable is process-wide. Both
  drivers run it and nothing in it is skipped for the old driver.
