using System.Globalization;
using Apache.Arrow;

namespace Snowflake.Data.Core.DataConversion.ResultSetConversion;

/// <summary>
/// Reads the instant of a TIMESTAMP value as whole seconds since the Unix epoch and nanoseconds after them.
/// </summary>
/// <remarks>
/// The instant is either Int64 units of 10^-scale seconds, or an Int64 <c>epoch</c> in whole seconds rounded
/// down with an Int32 <c>fraction</c> of 0 to 999,999,999 nanoseconds. A TIMESTAMP_NTZ or TIMESTAMP_LTZ column
/// is the units for scale 0 to 7 and a struct of the two for scale 8 and 9; <see cref="TryBind"/> reads both.
/// A TIMESTAMP_TZ column carries the units for scale 0 to 3 and the two for scale 4 to 9 in its own struct.
/// Either way the nanoseconds are never negative, so 1969-12-31 23:59:59.5 is -1 seconds and 500,000,000
/// nanoseconds.
/// </remarks>
internal sealed class EpochTimestampArray
{
    internal const int MaxScale = 9;

    private const long NanosecondsPerTick = 100;

    private readonly int _scale;
    private readonly long _unitsPerSecond;

    private Int64Array? _units;
    private Int64Array? _epochs;
    private Int32Array? _fractions;

    internal EpochTimestampArray(long scale)
    {
        if (scale is < 0 or > MaxScale)
            throw new ArgumentOutOfRangeException(nameof(scale));

        _scale = (int)scale;
        _unitsPerSecond = PowerOfTen(_scale);
    }

    /// <summary>Binds <paramref name="array"/>, or returns false when it has neither layout.</summary>
    internal bool TryBind(IArrowArray array)
    {
        switch (array)
        {
            case Int64Array units:
                BindUnits(units);
                return true;
            case StructArray { Fields.Count: 2 } structArray
                when structArray.Fields[0] is Int64Array epochs && structArray.Fields[1] is Int32Array fractions:
                BindEpochs(epochs, fractions);
                return true;
            default:
                return false;
        }
    }

    internal void BindUnits(Int64Array units)
    {
        Unbind();
        _units = units;
    }

    internal void BindEpochs(Int64Array epochs, Int32Array fractions)
    {
        Unbind();
        _epochs = epochs;
        _fractions = fractions;
    }

    internal void Unbind()
    {
        _units = null;
        _epochs = null;
        _fractions = null;
    }

    internal long Seconds(int row) => _units is not null
        ? FloorDivide(_units.Values[row], _unitsPerSecond)
        : _epochs!.Values[row];

    internal int Nanoseconds(int row) => _units is not null
        ? (int)(FloorModulo(_units.Values[row], _unitsPerSecond) * PowerOfTen(MaxScale - _scale))
        : _fractions!.Values[row];

    /// <summary>
    /// The 100 ns ticks since the Unix epoch, rounded down, or null when they do not fit in a <see cref="long"/>.
    /// </summary>
    internal long? TicksSinceEpoch(int row) => Ticks(row, towardZero: false);

    /// <summary>
    /// The 100 ns ticks since the Unix epoch with the digits below 100 ns dropped toward zero, so a value before the
    /// epoch rounds up: 1969-12-31 23:59:59.123456789 is 23:59:59.1234568. Null when they do not fit in a
    /// <see cref="long"/>.
    /// </summary>
    internal long? TicksSinceEpochTowardZero(int row) => Ticks(row, towardZero: true);

    /// <summary>
    /// The signed seconds since the epoch with exactly scale decimal places, the text Snowflake sends in a JSON
    /// result: <c>1705314600.123</c> at scale 3, <c>-0.500</c> for half a second before the epoch.
    /// </summary>
    internal string SecondsText(int row)
    {
        var seconds = Seconds(row);
        if (_scale == 0)
            return seconds.ToString(CultureInfo.InvariantCulture);

        var fractionUnits = Nanoseconds(row) / PowerOfTen(MaxScale - _scale);
        if (seconds < 0 && fractionUnits > 0)
            return "-" + Format(-(seconds + 1), _unitsPerSecond - fractionUnits);

        return Format(seconds, fractionUnits);
    }

    /// <summary>
    /// The fraction of the second on the wall clock with exactly scale digits after a <c>.</c>, or empty at scale 0:
    /// <c>.500</c> at scale 3 for half a second before the epoch.
    /// </summary>
    internal string FractionText(int row) => _scale == 0
        ? string.Empty
        : "." + (Nanoseconds(row) / PowerOfTen(MaxScale - _scale)).ToString(CultureInfo.InvariantCulture).PadLeft(_scale, '0');

    private long? Ticks(int row, bool towardZero)
    {
        var seconds = Seconds(row);
        var nanoseconds = Nanoseconds(row);
        var roundUp = towardZero && seconds < 0 && nanoseconds % NanosecondsPerTick != 0 ? 1 : 0;
        try
        {
            return checked(seconds * TimeSpan.TicksPerSecond + nanoseconds / NanosecondsPerTick + roundUp);
        }
        catch (OverflowException)
        {
            return null;
        }
    }

    private string Format(long wholeSeconds, long fractionUnits) =>
        wholeSeconds.ToString(CultureInfo.InvariantCulture) + "."
        + fractionUnits.ToString(CultureInfo.InvariantCulture).PadLeft(_scale, '0');

    private static long FloorDivide(long value, long divisor)
    {
        var quotient = value / divisor;
        return value % divisor < 0 ? quotient - 1 : quotient;
    }

    private static long FloorModulo(long value, long divisor)
    {
        var remainder = value % divisor;
        return remainder < 0 ? remainder + divisor : remainder;
    }

    private static long PowerOfTen(int exponent)
    {
        var result = 1L;
        for (var i = 0; i < exponent; i++)
            result *= 10;
        return result;
    }
}
