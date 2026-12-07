namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// The Snowflake type of a bound parameter and its value as text. <paramref name="ArrayTexts"/> is null for a scalar
/// binding and holds the text of each row for an array binding, whose <paramref name="Text"/> is null. An empty array
/// binding has no <paramref name="Type"/>.
/// </summary>
internal readonly record struct ParameterBinding(SFDataType? Type, string? Text, IReadOnlyList<string?>? ArrayTexts);
