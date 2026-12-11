using Snowflake.Data.Core.DataConversion.ResultSetConversion;

namespace Snowflake.Data.Tests.Compatibility;

/// <summary>
/// The previous driver's conversions switch, <see cref="OldConversionEnvironment.VariableName"/>. The assembly
/// starts with it unset. A test class that needs it on holds <see cref="Enable"/> for its whole lifetime and
/// sits in a collection that disables parallelization, because the variable is process-wide.
/// </summary>
public static class OldConversionsFlag
{
    public static bool IsEnabled => OldConversionEnvironment.IsEnabled();

    /// <summary>
    /// The new driver with the flag on, reading a JSON result. A row whose old JSON result needs server text
    /// the driver no longer has is skipped here.
    /// </summary>
    public static bool IsOldJsonOnNewDriver =>
        TestDriver.Current == TestDriver.Kind.New && IsEnabled && ResultFormatLane.IsJson;

    public static void Clear() =>
        Environment.SetEnvironmentVariable(OldConversionEnvironment.VariableName, null);

    public static IDisposable Enable() => new EnabledScope();

    private sealed class EnabledScope : IDisposable
    {
        private readonly string? _previous =
            Environment.GetEnvironmentVariable(OldConversionEnvironment.VariableName);

        public EnabledScope() =>
            Environment.SetEnvironmentVariable(OldConversionEnvironment.VariableName, "1");

        public void Dispose() =>
            Environment.SetEnvironmentVariable(OldConversionEnvironment.VariableName, _previous);
    }
}
