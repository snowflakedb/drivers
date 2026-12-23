using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>Whether a result reads with the default conversions or the previous driver's.</summary>
internal enum ConversionMode
{
    /// <summary>The same conversions for a JSON result and an Arrow result.</summary>
    Default,

    /// <summary>The previous driver's conversions for a JSON result.</summary>
    OldJson,

    /// <summary>The previous driver's conversions for an Arrow result.</summary>
    OldArrow,
}

/// <summary>The result format named by <see cref="ResultSetDescriptor.QueryResultFormat"/>.</summary>
internal enum ResultShape
{
    /// <summary>JSON, or a descriptor that does not name Arrow.</summary>
    Json,

    Arrow,
}

/// <summary>
/// How one result converts its values. <see cref="OldConversions"/> is the process environment when the result
/// set is built, and <see cref="Shape"/> is that result's format. <see cref="Mode"/> hides <see cref="Shape"/>
/// while <see cref="OldConversions"/> is false, so the default conversions cannot depend on the format.
/// <see cref="NumberOverflowAsString"/> is the connection's <see cref="DsnParamsRegistry.AllowNumberOverflowAsString"/>.
/// </summary>
internal readonly record struct ConversionOptions(bool OldConversions, ResultShape Shape, bool NumberOverflowAsString = false)
{
    private readonly TimeZoneInfo? _sessionTimeZone;

    internal static ConversionOptions Default { get; } = new(false, ResultShape.Arrow);

    /// <summary>The time zone TIMESTAMP_LTZ values are read in: the machine's local time zone unless set.</summary>
    internal TimeZoneInfo SessionTimeZone
    {
        get => _sessionTimeZone ?? TimeZoneInfo.Local;
        init => _sessionTimeZone = value;
    }

    /// <summary>The session's <c>DATE_OUTPUT_FORMAT</c>, or null when the server default <c>YYYY-MM-DD</c> applies.</summary>
    internal string? DateOutputFormat { get; init; }

    internal ConversionMode Mode => !OldConversions
        ? ConversionMode.Default
        : Shape == ResultShape.Json ? ConversionMode.OldJson : ConversionMode.OldArrow;

    /// <summary>
    /// The options for <paramref name="descriptor"/>. Reads <see cref="OldConversionEnvironment.VariableName"/>
    /// once.
    /// </summary>
    internal static ConversionOptions Resolve(ResultSetDescriptor descriptor, bool numberOverflowAsString) =>
        new(OldConversionEnvironment.IsEnabled(), ShapeOf(descriptor), numberOverflowAsString);

    /// <summary>
    /// Arrow when the descriptor's format is <c>arrow</c> in any case. Every other value, including absent and
    /// empty, is JSON.
    /// </summary>
    internal static ResultShape ShapeOf(ResultSetDescriptor descriptor) =>
        descriptor.HasQueryResultFormat
        && descriptor.QueryResultFormat.Equals("arrow", StringComparison.OrdinalIgnoreCase)
            ? ResultShape.Arrow
            : ResultShape.Json;
}

/// <summary>
/// Reads <see cref="VariableName"/> from the process environment on every call. Callers keep the answer in
/// <see cref="ConversionOptions"/>.
/// </summary>
internal static class OldConversionEnvironment
{
    internal const string VariableName = "SNOWFLAKE_DOTNET_ENFORCE_OLD_CONVERSIONS";

    internal static bool IsEnabled() => Parse(Environment.GetEnvironmentVariable(VariableName));

    /// <summary>
    /// True when <paramref name="value"/>, trimmed, is <c>1</c> or <c>true</c> in any case. Anything else,
    /// including null and empty, is false.
    /// </summary>
    internal static bool Parse(string? value)
    {
        if (value is null || string.IsNullOrWhiteSpace(value))
            return false;

        var trimmed = value.Trim();
        return trimmed == "1" || trimmed.Equals("true", StringComparison.OrdinalIgnoreCase);
    }
}
