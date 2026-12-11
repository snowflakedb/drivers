using System.Globalization;
using System.Text;

namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// Writes stageable parameter bindings as the UTF-8 CSV file sf_core uploads to the bind stage.
/// </summary>
/// <remarks>
/// <para>
/// Each row of the array bindings is one line, with one cell per parameter in position order. A null value is an empty
/// unquoted cell, and every other value is quoted, so an empty string stays distinct from NULL.
/// </para>
/// <para>
/// The server loads the file into the statement's columns like a COPY, so temporal values are written as literals
/// instead of the epoch counts the inline JSON bindings carry: DATE as <c>yyyy-MM-dd</c>, TIME as
/// <c>HH:mm:ss.fffffff</c>, TIMESTAMP_NTZ as <c>yyyy-MM-dd HH:mm:ss.fffffff</c>, TIMESTAMP_LTZ as that instant in the
/// session time zone with its offset there, and TIMESTAMP_TZ as its wall-clock time with its own offset. Other types
/// keep their inline text. A TIMESTAMP_LTZ value loaded into a TIMESTAMP_NTZ or TIMESTAMP_TZ column then keeps the
/// session wall-clock time, as it does when the binding is sent with the query.
/// </para>
/// </remarks>
internal static class StageBindingsCsvWriter
{
    private const string DateFormat = "yyyy-MM-dd";
    private const string TimeFormat = @"hh\:mm\:ss\.fffffff";
    private const string TimestampFormat = "yyyy-MM-dd HH:mm:ss.fffffff";
    private const string TimestampWithOffsetFormat = "yyyy-MM-dd HH:mm:ss.fffffff zzz";

    internal static byte[] Write(ParameterBindings bindings, TimeZoneInfo sessionTimeZone)
    {
        var columns = bindings.StageColumns;
        var rowCount = columns.Count == 0 ? 0 : columns[0].Texts.Count;
        var csv = new StringBuilder();
        for (var row = 0; row < rowCount; row++)
        {
            for (var column = 0; column < columns.Count; column++)
            {
                if (column > 0)
                    csv.Append(',');

                AppendCell(csv, columns[column].Type, columns[column].Texts[row], sessionTimeZone);
            }

            csv.Append('\n');
        }

        return Encoding.UTF8.GetBytes(csv.ToString());
    }

    private static void AppendCell(StringBuilder csv, SFDataType type, string? text, TimeZoneInfo sessionTimeZone)
    {
        if (text is null)
            return;

        csv.Append('"').Append(ToCsvText(type, text, sessionTimeZone).Replace("\"", "\"\"")).Append('"');
    }

    private static string ToCsvText(SFDataType type, string text, TimeZoneInfo sessionTimeZone) => type switch
    {
        SFDataType.DATE => ParameterValueConverter.DateFromText(text).ToString(DateFormat, CultureInfo.InvariantCulture),
        SFDataType.TIME => ParameterValueConverter.TimeFromText(text).ToString(TimeFormat, CultureInfo.InvariantCulture),
        SFDataType.TIMESTAMP_NTZ => ParameterValueConverter.TimestampNtzFromText(text).ToString(TimestampFormat, CultureInfo.InvariantCulture),
        SFDataType.TIMESTAMP_LTZ => TimeZoneInfo.ConvertTime(ParameterValueConverter.TimestampLtzFromText(text), sessionTimeZone)
            .ToString(TimestampWithOffsetFormat, CultureInfo.InvariantCulture),
        SFDataType.TIMESTAMP_TZ => ParameterValueConverter.TimestampTzFromText(text).ToString(TimestampWithOffsetFormat, CultureInfo.InvariantCulture),
        _ => text,
    };
}
