using System.Globalization;
using Apache.Arrow;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// The readers TIMESTAMP_NTZ and TIMESTAMP_LTZ share: both carry an instant as an <see cref="EpochTimestampArray"/>
/// and send it in a JSON result as the signed seconds since the Unix epoch.
/// </summary>
/// <remarks>
/// <para>
/// The numeric and <see cref="bool"/> readers read those seconds written with exactly scale decimal places, for
/// example <c>1705314600.123</c> at scale 3. <see cref="decimal"/>, <see cref="double"/> and <see cref="float"/>
/// parse that text. The integer readers need scale 0 and a value that fits the target. <see cref="bool"/> is true
/// when the text starts with <c>1</c>. <see cref="char"/> is a conversion error because the text read as
/// <see cref="string"/> is longer than one character. A NULL value read as any of these types, or as
/// <see cref="Guid"/>, is a conversion error, and a non-NULL value read as <see cref="Guid"/> is too.
/// </para>
/// <para>
/// Old-conversions mode reads the same numeric and <see cref="bool"/> values for a JSON result, and
/// <see cref="char"/> is the first character of the seconds text. For an Arrow result the numeric,
/// <see cref="bool"/> and <see cref="char"/> readers are conversion errors.
/// </para>
/// </remarks>
internal abstract class EpochSecondsColumnConverter :
    ColumnConverter,
    IValueReader<decimal>,
    IValueReader<double>,
    IValueReader<float>,
    IValueReader<long>,
    IValueReader<int>,
    IValueReader<short>,
    IValueReader<byte>,
    IValueReader<bool>,
    IValueReader<char>,
    IValueReader<Guid>
{
    private readonly long _scale;

    private protected EpochSecondsColumnConverter(string snowflakeType, long scale, ConversionOptions options)
        : base(snowflakeType, options)
    {
        _scale = scale;
        Timestamps = new EpochTimestampArray(scale);
    }

    private protected EpochTimestampArray Timestamps { get; }

    decimal IValueReader<decimal>.Read(int row) =>
        decimal.Parse(SecondsText(row, typeof(decimal)), NumberStyles.Number, CultureInfo.InvariantCulture);

    double IValueReader<double>.Read(int row) =>
        double.Parse(SecondsText(row, typeof(double)), NumberStyles.Float, CultureInfo.InvariantCulture);

    float IValueReader<float>.Read(int row) =>
        float.Parse(SecondsText(row, typeof(float)), NumberStyles.Float, CultureInfo.InvariantCulture);

    long IValueReader<long>.Read(int row) => WholeSeconds(row, typeof(long), long.MinValue, long.MaxValue);

    int IValueReader<int>.Read(int row) => (int)WholeSeconds(row, typeof(int), int.MinValue, int.MaxValue);

    short IValueReader<short>.Read(int row) =>
        (short)WholeSeconds(row, typeof(short), short.MinValue, short.MaxValue);

    byte IValueReader<byte>.Read(int row) => (byte)WholeSeconds(row, typeof(byte), byte.MinValue, byte.MaxValue);

    bool IValueReader<bool>.Read(int row) => SecondsText(row, typeof(bool))[0] == '1';

    char IValueReader<char>.Read(int row)
    {
        ThrowUnlessSecondsReadable(row, typeof(char));
        return TextAsChar(row);
    }

    Guid IValueReader<Guid>.Read(int row)
    {
        ThrowIfNull(row, typeof(Guid));
        throw ConversionFailed(typeof(Guid));
    }

    protected override void OnUnbind() => Timestamps.Unbind();

    protected override void OnBind(IArrowArray array)
    {
        if (!Timestamps.TryBind(array))
            throw UnexpectedArrowType(array);
    }

    private string SecondsText(int row, Type target)
    {
        ThrowUnlessSecondsReadable(row, target);
        return Timestamps.SecondsText(row);
    }

    private long WholeSeconds(int row, Type target, long min, long max)
    {
        ThrowUnlessSecondsReadable(row, target);
        var seconds = Timestamps.Seconds(row);
        if (_scale != 0 || seconds < min || seconds > max)
            throw ConversionFailed(target);

        return seconds;
    }

    private void ThrowUnlessSecondsReadable(int row, Type target)
    {
        ThrowIfNull(row, target);
        if (IsOldArrow)
            throw ConversionFailed(target);
    }
}
