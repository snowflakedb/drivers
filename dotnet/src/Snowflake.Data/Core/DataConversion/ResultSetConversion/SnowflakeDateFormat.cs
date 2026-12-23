using System.Globalization;
using System.Text;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// A Snowflake output format such as <c>DATE_OUTPUT_FORMAT</c>, compiled once and rendered for many DATE values with
/// English month and day names. It follows the sf_output_format crate, whose output is compared with the server's.
/// </summary>
/// <remarks>
/// Elements match longest first and ignore the case of ASCII letters, except that only an upper-case <c>U</c> starts
/// <c>UUUU</c>. Text in double quotes is literal, <c>""</c> is one double quote, and every other character is literal.
/// A DATE has no time of day and no offset, so time elements render midnight, the offset elements render <c>Z</c>,
/// <c>TZD</c> renders <c>GMT</c>, and a bare <c>FF</c> renders no digits, as for a column of scale 0.
/// </remarks>
internal sealed class SnowflakeDateFormat
{
    private const int MaxFractionDigits = 9;

    private static readonly (string Token, Element Element)[] Tokens =
    [
        ("PM", new(ElementKind.Meridiem)),
        ("AM", new(ElementKind.Meridiem)),
        ("P", new(ElementKind.MeridiemInitial)),
        ("DDD", new(ElementKind.Day, Width: 3)),
        ("DD", new(ElementKind.Day, Width: 2)),
        ("DY", new(ElementKind.WeekdayAbbreviation)),
        ("D", new(ElementKind.Day)),
        ("HH24", new(ElementKind.Hour24, Width: 2)),
        ("HH12", new(ElementKind.Hour12, Width: 2)),
        ("HH", new(ElementKind.Hour24, Width: 2)),
        ("H24", new(ElementKind.Hour24)),
        ("H12", new(ElementKind.Hour12)),
        ("H", new(ElementKind.Hour24)),
        ("MMMM", new(ElementKind.MonthName)),
        ("MM", new(ElementKind.Month, Width: 2)),
        ("MI", new(ElementKind.Minute, Width: 2)),
        ("MON", new(ElementKind.MonthAbbreviation)),
        ("ME", new(ElementKind.Minute)),
        ("MO", new(ElementKind.Month)),
        ("SS", new(ElementKind.Second, Width: 2)),
        ("S", new(ElementKind.Second)),
        ("TZD", new(ElementKind.Literal, Literal: "GMT")),
        ("TZH:TZM", new(ElementKind.Literal, Literal: "Z")),
        ("TZHTZM", new(ElementKind.Literal, Literal: "Z")),
        ("TZHTZH", new(ElementKind.Literal, Literal: "Z")),
        ("TZH", new(ElementKind.Literal, Literal: "Z")),
        ("UUUU", new(ElementKind.Year4)),
        ("YYYY", new(ElementKind.Year4)),
        ("YY", new(ElementKind.Year2, Width: 2)),
        ("Y", new(ElementKind.Year2)),
    ];

    private readonly Element[] _elements;

    private SnowflakeDateFormat(Element[] elements) => _elements = elements;

    private enum ElementKind
    {
        Literal,
        Year4,
        Year2,
        MonthName,
        MonthAbbreviation,
        Month,
        Day,
        WeekdayAbbreviation,
        Hour24,
        Hour12,
        Minute,
        Second,
        Meridiem,
        MeridiemInitial,
        Fraction,
    }

    internal static SnowflakeDateFormat Compile(string format)
    {
        var elements = new List<Element>();
        var index = 0;
        while (index < format.Length)
        {
            if (format[index] == '"')
            {
                index = CompileQuoted(format, index, elements);
                continue;
            }

            var (length, element) = Match(format, index);
            elements.Add(element);
            index += length;
        }

        return new SnowflakeDateFormat(elements.ToArray());
    }

    internal string Format(DateTime value)
    {
        var text = new StringBuilder(_elements.Length * 4);
        foreach (var element in _elements)
            Render(element, value, text);
        return text.ToString();
    }

    private static int CompileQuoted(string format, int index, List<Element> elements)
    {
        if (index + 1 < format.Length && format[index + 1] == '"')
        {
            elements.Add(new Element(ElementKind.Literal, Literal: "\""));
            return index + 2;
        }

        var close = format.IndexOf('"', index + 1);
        var end = close < 0 ? format.Length : close;
        elements.Add(new Element(ElementKind.Literal, Literal: format.Substring(index + 1, end - index - 1)));
        return close < 0 ? format.Length : close + 1;
    }

    private static (int Length, Element Element) Match(string format, int index)
    {
        if (StartsWith(format, index, "FF"))
        {
            var digitIndex = index + 2;
            return digitIndex < format.Length && format[digitIndex] is >= '0' and <= '9'
                ? (3, new Element(ElementKind.Fraction, Width: format[digitIndex] - '0'))
                : (2, new Element(ElementKind.Fraction));
        }

        foreach (var (token, element) in Tokens)
        {
            if ((token[0] != 'U' || format[index] == 'U') && StartsWith(format, index, token))
                return (token.Length, element);
        }

        return (1, new Element(ElementKind.Literal, Literal: format[index].ToString()));
    }

    private static bool StartsWith(string format, int index, string token)
    {
        if (format.Length - index < token.Length)
            return false;

        for (var i = 0; i < token.Length; i++)
        {
            if (AsciiUpper(format[index + i]) != token[i])
                return false;
        }

        return true;
    }

    private static char AsciiUpper(char value) => value is >= 'a' and <= 'z' ? (char)(value - ('a' - 'A')) : value;

    private static void Render(Element element, DateTime value, StringBuilder text)
    {
        var names = DateTimeFormatInfo.InvariantInfo;
        switch (element.Kind)
        {
            case ElementKind.Literal:
                text.Append(element.Literal);
                break;
            case ElementKind.Year4:
                AppendNumber(text, value.Year, 4);
                break;
            case ElementKind.Year2:
                AppendNumber(text, value.Year % 100, element.Width);
                break;
            case ElementKind.MonthName:
                text.Append(names.MonthNames[value.Month - 1]);
                break;
            case ElementKind.MonthAbbreviation:
                text.Append(names.AbbreviatedMonthNames[value.Month - 1]);
                break;
            case ElementKind.Month:
                AppendNumber(text, value.Month, element.Width);
                break;
            case ElementKind.Day:
                AppendNumber(text, value.Day, element.Width);
                break;
            case ElementKind.WeekdayAbbreviation:
                text.Append(names.AbbreviatedDayNames[(int)value.DayOfWeek]);
                break;
            case ElementKind.Hour24:
                AppendNumber(text, value.Hour, element.Width);
                break;
            case ElementKind.Hour12:
                AppendNumber(text, value.Hour % 12 == 0 ? 12 : value.Hour % 12, element.Width);
                break;
            case ElementKind.Minute:
                AppendNumber(text, value.Minute, element.Width);
                break;
            case ElementKind.Second:
                AppendNumber(text, value.Second, element.Width);
                break;
            case ElementKind.Meridiem:
                text.Append(value.Hour < 12 ? "AM" : "PM");
                break;
            case ElementKind.MeridiemInitial:
                text.Append(value.Hour < 12 ? 'A' : 'P');
                break;
            case ElementKind.Fraction:
                AppendFraction(text, value, element.Width);
                break;
        }
    }

    private static void AppendNumber(StringBuilder text, long value, int width)
    {
        var digits = 1;
        for (var rest = value / 10; rest > 0; rest /= 10)
            digits++;
        text.Append('0', Math.Max(0, width - digits));
        text.Append(value);
    }

    private static void AppendFraction(StringBuilder text, DateTime value, int digits)
    {
        if (digits is 0 or > MaxFractionDigits)
            return;

        var nanoseconds = value.Ticks % TimeSpan.TicksPerSecond * 100;
        var divisor = 1L;
        for (var i = digits; i < MaxFractionDigits; i++)
            divisor *= 10;
        AppendNumber(text, nanoseconds / divisor, digits);
    }

    private readonly record struct Element(ElementKind Kind, string? Literal = null, int Width = 0);
}
