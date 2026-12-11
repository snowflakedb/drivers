using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnParserTest
{
    private static readonly DsnParamStore Store = new(NullLogger.Instance);

    private static readonly DsnParamContext Context = new("MYKEY", null, NullLogger.Instance);

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("15", 15_000)]
    [InlineData("15s", 15_000)]
    [InlineData("15S", 15_000)]
    [InlineData("2m", 120_000)]
    [InlineData("500ms", 500)]
    [InlineData("500MS", 500)]
    [InlineData("0", 0)]
    public void TimeoutAcceptsLegacyUnits(string raw, int milliseconds)
    {
        Assert.True(DsnParser.Instance.TryParse<TimeSpan>(raw, out var value));
        Assert.Equal(TimeSpan.FromMilliseconds(milliseconds), value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("-1")]
    [InlineData("-5s")]
    public void NegativeTimeoutIsInfinite(string raw)
    {
        Assert.True(DsnParser.Instance.TryParse<TimeSpan>(raw, out var value));
        Assert.Equal(Timeout.InfiniteTimeSpan, value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1h")]
    [InlineData("9999999999")]
    [InlineData("1 s")]
    [InlineData("s")]
    public void TimeoutRejectsOtherFormats(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<TimeSpan>(raw, out _));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1", 1)]
    [InlineData(" 7 ", 7)]
    [InlineData("-1", -1)]
    public void IntParsesDecimal(string raw, int expected)
    {
        Assert.True(DsnParser.Instance.TryParse<int>(raw, out var value));
        Assert.Equal(expected, value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("1", 1L)]
    [InlineData(" 7 ", 7L)]
    [InlineData("-1", -1L)]
    [InlineData("185542587100800", 185542587100800L)]
    public void LongAndNullableTypesParseDecimal(string raw, long expected)
    {
        Assert.True(DsnParser.Instance.TryParse<long>(raw, out var wide));
        Assert.Equal(expected, wide);
        Assert.True(DsnParser.Instance.TryParse<long?>(raw, out var nullableWide));
        Assert.Equal(expected, nullableWide);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("7", 7)]
    [InlineData("-2147483648", int.MinValue)]
    [InlineData("2147483647", int.MaxValue)]
    public void NullableIntParsesDecimalInRange(string raw, int expected)
    {
        Assert.True(DsnParser.Instance.TryParse<int?>(raw, out var value));
        Assert.Equal(expected, value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("2147483648")]
    [InlineData("-2147483649")]
    public void NullableIntRejectsDecimalOutOfRange(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<int?>(raw, out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullableIntFormatsInvariantDecimal()
    {
        Assert.Equal("-5", DsnParser.Instance.Format<int?>(-5));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("abc")]
    [InlineData("1.5")]
    [InlineData("9223372036854775808")]
    [InlineData("  ")]
    public void LongTypesRejectNonNumbersAndOverflow(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<long>(raw, out _));
        Assert.False(DsnParser.Instance.TryParse<long?>(raw, out _));
        Assert.False(DsnParser.Instance.TryParse<int?>(raw, out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LongFormatsInvariantDecimal()
    {
        Assert.Equal("185542587100800", DsnParser.Instance.Format(185542587100800L));
        Assert.Equal("-5", DsnParser.Instance.Format<long?>(-5L));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("abc")]
    [InlineData("2147483648")]
    public void IntRejectsNonNumbersAndOverflow(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<int>(raw, out _));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("TRUE", true)]
    [InlineData("false", false)]
    [InlineData("1", true)]
    [InlineData("0", false)]
    [InlineData("On", true)]
    [InlineData("OFF", false)]
    [InlineData(" on ", true)]
    [InlineData("\tfalse\n", false)]
    public void BoolAcceptsCoreTokensInAnyCase(string raw, bool expected)
    {
        Skip.OnOldDriver("BD#boolean-values-accept-1-0-on-off", "pins the new driver's behavior");
        Assert.True(DsnParser.Instance.TryParse<bool>(raw, out var value));
        Assert.Equal(expected, value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("yes")]
    [InlineData("no")]
    [InlineData("2")]
    [InlineData("-1")]
    [InlineData("o n")]
    public void BoolRejectsOtherWords(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<bool>(raw, out _));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("originalpool", ChangedSessionBehavior.OriginalPool)]
    [InlineData("0", ChangedSessionBehavior.OriginalPool)]
    [InlineData("Destroy", ChangedSessionBehavior.Destroy)]
    [InlineData(" Destroy ", ChangedSessionBehavior.Destroy)]
    [InlineData(" 0 ", ChangedSessionBehavior.OriginalPool)]
    public void EnumAcceptsNamesAndDefinedNumbers(string raw, ChangedSessionBehavior expected)
    {
        Assert.True(DsnParser.Instance.TryParse<ChangedSessionBehavior>(raw, out var value));
        Assert.Equal(expected, value);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("recycle")]
    [InlineData("2")]
    public void EnumRejectsUndefinedValues(string raw)
    {
        Assert.False(DsnParser.Instance.TryParse<ChangedSessionBehavior>(raw, out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TryParseOfDoubleThrowsNotSupported()
    {
        Assert.Throws<NotSupportedException>(() => DsnParser.Instance.TryParse<double>("1", out _));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FormatOfDoubleThrowsNotSupported()
    {
        Assert.Throws<NotSupportedException>(() => DsnParser.Instance.Format(1.5));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FormattedValuesParseBack()
    {
        AssertRoundTrip(-7);
        AssertRoundTrip(true);
        AssertRoundTrip(ChangedSessionBehavior.OriginalPool);
        AssertRoundTrip(TimeSpan.FromMilliseconds(1500));
        AssertRoundTrip(Timeout.InfiniteTimeSpan);
        AssertRoundTrip(" as written ");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(1, true, true)]
    [InlineData(0, false, true)]
    [InlineData(-1, false, false)]
    public void RangeRejectsValuesBelowMinimum(int value, bool positive, bool nonNegative)
    {
        AssertRange<int>(Range<int>.AtLeast(1), value, positive);
        AssertRange<int>(Range<int>.NonNegative, value, nonNegative);
        AssertRange<long?>(Range<long>.NonNegative, value, nonNegative);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(-1, false)]
    [InlineData(0, true)]
    [InlineData(10, true)]
    [InlineData(11, false)]
    public void RangeBetweenRejectsValuesOutsideBothBounds(long value, bool accepted)
    {
        AssertRange<long>(Range<long>.Between(0, 10), value, accepted);
        AssertRange<long?>(Range<long>.Between(0, 10), value, accepted);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RangeAcceptsAbsentNullableValue()
    {
        Assert.True(((IDsnParamValidator<long?>)Range<long>.NonNegative).TryValidate(Context, Store, null, out var error));
        Assert.Null(error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FiniteTimeoutRejectsInfinite()
    {
        Assert.True(FiniteTimeout.Instance.TryValidate(Context, Store, TimeSpan.Zero, out _));
        Assert.False(FiniteTimeout.Instance.TryValidate(Context, Store, Timeout.InfiniteTimeSpan, out var error));
        Assert.Equal(SFError.INVALID_CONNECTION_STRING, error.Error);
        Assert.Equal("MYKEY cannot be infinite.", Assert.Single(error.Args));
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(-1, "0")]
    [InlineData(0, "0")]
    [InlineData(1, "1")]
    [InlineData(1500, "2")]
    [InlineData(300_000, "300")]
    public void FormatForCoreWritesTimeoutInWholeSecondsRoundedUpAndInfiniteAsZero(int milliseconds, string expected)
    {
        var timeout = milliseconds < 0 ? Timeout.InfiniteTimeSpan : TimeSpan.FromMilliseconds(milliseconds);

        Assert.Equal(expected, DsnParser.Instance.FormatForCore(timeout));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FormatForCoreWritesNonTimeoutLikeFormat()
    {
        Assert.Equal("true", DsnParser.Instance.FormatForCore(true));
        Assert.Equal("-7", DsnParser.Instance.FormatForCore(-7));
        Assert.Equal(" as written ", DsnParser.Instance.FormatForCore(" as written "));
    }

    private static void AssertRoundTrip<T>(T value)
    {
        Assert.True(DsnParser.Instance.TryParse<T>(DsnParser.Instance.Format(value), out var parsed));
        Assert.Equal(value, parsed);
    }

    private static void AssertRange<T>(IDsnParamValidator<T> range, T value, bool accepted)
    {
        Assert.Equal(accepted, range.TryValidate(Context, Store, value, out var error));
        if (accepted)
            return;

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, error!.Error);
        Assert.Equal("Invalid value of parameter MYKEY.", Assert.Single(error.Args));
    }
}
