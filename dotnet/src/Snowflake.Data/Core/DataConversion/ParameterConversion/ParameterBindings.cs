using System.Data.Common;
using System.Globalization;

namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// The bindings of a command's parameters by parameter name, as <see cref="ParameterBindingResolver"/> resolves them,
/// together with any <see cref="MultiStatementCountParameterName"/> statement option carried in the same collection.
/// </summary>
/// <remarks>
/// When two parameters share a name, the later one wins. A parameter named <see cref="MultiStatementCountParameterName"/>
/// is stored in <see cref="MultiStatementCount"/> rather than <see cref="ByName"/>. The bindings can be sent through a
/// stage only when every parameter in <see cref="ByName"/> is a non-empty array binding with the same number of rows
/// and the parameters are named by their positions, <c>1</c> to <c>n</c>; <see cref="StageCellCount"/> is zero otherwise.
/// </remarks>
internal sealed class ParameterBindings
{
    internal const string MultiStatementCountParameterName = "MULTI_STATEMENT_COUNT";

    internal static readonly ParameterBindings None = new(new Dictionary<string, ParameterBinding>(), multiStatementCount: null);

    private ParameterBindings(Dictionary<string, ParameterBinding> byName, long? multiStatementCount)
    {
        ByName = byName;
        MultiStatementCount = multiStatementCount;
        StageColumns = OrderedByPosition(byName);
        StageCellCount = StageColumns.Count == 0 ? 0 : StageColumns[0].Texts.Count * StageColumns.Count;
    }

    internal IReadOnlyDictionary<string, ParameterBinding> ByName { get; }

    /// <summary>
    /// The value of the last <see cref="MultiStatementCountParameterName"/> parameter, or null when there was none.
    /// </summary>
    internal long? MultiStatementCount { get; }

    internal bool IsEmpty => ByName.Count == 0;

    /// <summary>The number of rows times the number of parameters, or zero when the bindings cannot be staged.</summary>
    internal int StageCellCount { get; }

    /// <summary>The bindings in parameter position order, or empty when they cannot be staged.</summary>
    internal IReadOnlyList<(SFDataType Type, IReadOnlyList<string?> Texts)> StageColumns { get; }

    internal bool HasStageTimestampLtz => StageColumns.Any(column => column.Type == SFDataType.TIMESTAMP_LTZ);

    /// <exception cref="Errors.SnowflakeDriverException">
    /// A parameter's value, or an element of it, cannot be bound as its type, or a
    /// <see cref="MultiStatementCountParameterName"/> parameter is null, <see cref="DBNull"/>, negative, or not a whole number.
    /// </exception>
    internal static ParameterBindings Resolve(DbParameterCollection parameters)
    {
        if (parameters.Count == 0)
            return None;

        var byName = new Dictionary<string, ParameterBinding>();
        DbParameter? multiStatementParam = null;
        foreach (DbParameter parameter in parameters)
        {
            if (IsMultiStatementCount(parameter))
                multiStatementParam = parameter;
            else
                byName[parameter.ParameterName] = ParameterBindingResolver.Resolve(parameter);
        }

        long? multiStatementCount = multiStatementParam is null ? null : ToCount(multiStatementParam.Value);
        return byName.Count == 0 && multiStatementCount is null
            ? None
            : new ParameterBindings(byName, multiStatementCount);
    }

    private static bool IsMultiStatementCount(DbParameter parameter) =>
        string.Equals(parameter.ParameterName, MultiStatementCountParameterName, StringComparison.Ordinal);

    private static long ToCount(object? value)
    {
        var count = value switch
        {
            sbyte v => v,
            byte v => v,
            short v => v,
            ushort v => v,
            int v => v,
            uint v => v,
            long v => v,
            ulong v when v <= long.MaxValue => (long)v,
            string s when long.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var parsed) => parsed,
            _ => throw InvalidCount(value, null),
        };

        if (count < 0)
            throw InvalidCount(value, null);

        return count;
    }

    private static Errors.SnowflakeDriverException InvalidCount(object? value, Exception? cause) =>
        new(SFError.INVALID_DATA_CONVERSION, null, cause, value is null or DBNull ? "NULL" : "[value hidden]",
            value?.GetType().ToString() ?? "null", nameof(Int64));

    private static IReadOnlyList<(SFDataType Type, IReadOnlyList<string?> Texts)> OrderedByPosition(Dictionary<string, ParameterBinding> byName)
    {
        var columns = new (SFDataType Type, IReadOnlyList<string?> Texts)[byName.Count];
        foreach (var named in byName)
        {
            if (named.Value is not { Type: { } type, ArrayTexts: { Count: > 0 } texts }
                || !TryGetPosition(named.Key, columns.Length, out var position))
                return [];

            columns[position - 1] = (type, texts);
        }

        var rowCount = columns.Length == 0 ? 0 : columns[0].Texts.Count;
        return columns.All(column => column.Texts.Count == rowCount) ? columns : [];
    }

    private static bool TryGetPosition(string name, int parameterCount, out int position) =>
        int.TryParse(name, NumberStyles.None, CultureInfo.InvariantCulture, out position)
        && position >= 1
        && position <= parameterCount
        && name == position.ToString(CultureInfo.InvariantCulture);
}
