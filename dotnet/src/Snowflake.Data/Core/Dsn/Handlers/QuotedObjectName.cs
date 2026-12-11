using System.Text.RegularExpressions;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Restores the double quotes the base parser strips from a database, schema, warehouse or role name, so a quoted,
/// case-sensitive identifier reaches the server quoted.
/// </summary>
/// <remarks>
/// When the raw value starts with <c>"</c> after its whitespace is removed, the trimmed raw value replaces the parsed
/// one, and inside surrounding double quotes <c>""</c> becomes <c>"</c>. Any other value keeps the parsed form, so a
/// value <see cref="System.Data.Common.DbConnectionStringBuilder"/> wrote in single quotes, such as <c>'"MyDb"'</c>,
/// reaches the server as <c>"MyDb"</c>. A value written through the builder's indexer has no raw form and is kept as
/// written.
/// </remarks>
internal sealed class QuotedObjectName : IDsnParamWriteHandler
{
    private static readonly Regex QuotedValue = new("^\"(.*)\"$", RegexOptions.CultureInvariant);

    private QuotedObjectName()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static QuotedObjectName Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        var rawValue = context.RawValue?.Trim();
        if (rawValue is null || rawValue.Length == 0 || rawValue[0] != '"')
            return;

        store.SetValue(context.ParamName, UnescapeQuotes(rawValue));
    }

    private static string UnescapeQuotes(string value)
    {
        var match = QuotedValue.Match(value);
        return match.Success ? $"\"{match.Groups[1].Value.Replace("\"\"", "\"")}\"" : value;
    }
}
