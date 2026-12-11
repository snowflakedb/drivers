using System.Data.Common;
using System.Globalization;

namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// The bindings of a command's parameters by parameter name, as <see cref="ParameterBindingResolver"/> resolves them.
/// </summary>
/// <remarks>
/// When two parameters share a name, the later one is bound. The bindings can be sent through a stage only when every
/// parameter is a non-empty array binding with the same number of rows and the parameters are named by their positions,
/// <c>1</c> to <c>n</c>; <see cref="StageCellCount"/> is zero otherwise.
/// </remarks>
internal sealed class ParameterBindings
{
    internal static readonly ParameterBindings None = new(new Dictionary<string, ParameterBinding>());

    private ParameterBindings(Dictionary<string, ParameterBinding> byName)
    {
        ByName = byName;
        StageColumns = OrderedByPosition(byName);
        StageCellCount = StageColumns.Count == 0 ? 0 : StageColumns[0].Texts.Count * StageColumns.Count;
    }

    internal IReadOnlyDictionary<string, ParameterBinding> ByName { get; }

    internal bool IsEmpty => ByName.Count == 0;

    /// <summary>The number of rows times the number of parameters, or zero when the bindings cannot be staged.</summary>
    internal int StageCellCount { get; }

    /// <summary>The bindings in parameter position order, or empty when they cannot be staged.</summary>
    internal IReadOnlyList<(SFDataType Type, IReadOnlyList<string?> Texts)> StageColumns { get; }

    internal bool HasStageTimestampLtz => StageColumns.Any(column => column.Type == SFDataType.TIMESTAMP_LTZ);

    /// <exception cref="Errors.SnowflakeDriverException">A parameter's value, or an element of it, cannot be bound as its type.</exception>
    internal static ParameterBindings Resolve(DbParameterCollection parameters)
    {
        if (parameters.Count == 0)
            return None;

        var byName = new Dictionary<string, ParameterBinding>();
        // TODO(SNOW-4429197): a parameter named MULTI_STATEMENT_COUNT is a statement parameter, not a binding.
        foreach (DbParameter parameter in parameters)
            byName[parameter.ParameterName] = ParameterBindingResolver.Resolve(parameter);

        return new ParameterBindings(byName);
    }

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
