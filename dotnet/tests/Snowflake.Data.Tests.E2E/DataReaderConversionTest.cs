extern alias OldDriver;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;

namespace Snowflake.Data.Tests.E2E;

public abstract class DataReaderConversionTestBase : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    protected DataReaderConversionTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    [SnowflakeFact]
    public async Task ConversionFailuresAreInvalidDataConversionAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 3000000000::NUMBER(38,0), NULL::NUMBER(38,0), 'abc'::VARCHAR, ''::VARCHAR, 'ab'::VARCHAR";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));

        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt32(0)).ErrorCode);
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt64(1)).ErrorCode);
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetInt64(2)).ErrorCode);
            if (OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson)
                Assert.False(reader.GetBoolean(2));
            else
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBoolean(2)).ErrorCode);
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(3)).ErrorCode);
            if (OldConversionsFlag.IsEnabled)
                Assert.Equal('a', reader.GetChar(4));
            else
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(4)).ErrorCode);
        }
        else
        {
            Assert.Throws<OverflowException>(() => reader.GetInt32(0));
            Assert.Throws<InvalidCastException>(() => reader.GetInt64(1));
            Assert.Throws<FormatException>(() => reader.GetInt64(2));
            Assert.Throws<IndexOutOfRangeException>(() => reader.GetChar(3));
            Assert.Equal('a', reader.GetChar(4));
        }

        GetterMatrix.AssertSnowflakeError(ReadTimeSpan, 270003);
        return;

        void ReadTimeSpan()
        {
            if (reader is OldSnowflakeDbDataReader oldReader)
                oldReader.GetTimeSpan(0);
            else
                Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);
        }
    }

    [SnowflakeFact]
    public async Task AnIntegerOutsideTheDecimalRangeIsInvalidDataConversionAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        using var cmd = connection.CreateCommand();
        cmd.CommandText = "SELECT 99999999999999999999999999999999999999::NUMBER(38,0)";
        using var reader = await cmd.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));

        Assert.Equal("99999999999999999999999999999999999999", reader.GetString(0));
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetValue(0)).ErrorCode);
            return;
        }

        Assert.Throws<OverflowException>(() => reader.GetValue(0));
    }

    [SnowflakeTheory]
    [InlineData("abcdef")]
    [InlineData("zażółć")]
    public async Task TextCopyGettersCopyTheTextAsync(string text)
    {
        await GetterMatrix.OnRowAsync(Fixture, Output, $"'{text}'::VARCHAR", reader =>
        {
            GetterMatrix.AssertChars(reader, 0, text);
            if (text.Any(static unit => unit > '\u007f')
                && BehaviorDifference.NewDriverOnly("BD#text-get-bytes-utf8")
                && !OldConversionsFlag.IsEnabled)
            {
                GetterMatrix.AssertBytes(reader, 0, Encoding.UTF8.GetBytes(text));
                return;
            }

            var bytes = !ResultFormatLane.IsJson && text.Any(static unit => unit > '\u007f')
                ? Encoding.ASCII.GetBytes(text)
                : Encoding.UTF8.GetBytes(text);
            GetterMatrix.AssertBytes(reader, 0, bytes);
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task CopyGettersOnNullThrowUnlessOldArrowCopiesNothingAsync()
    {
        await GetterMatrix.OnRowAsync(Fixture, Output, "NULL::VARCHAR", reader =>
        {
            var newDriver = BehaviorDifference.NewDriverOnly("BD#reader-copy-getters-on-null-throw");
            var copiesNothing = !ResultFormatLane.IsJson && (!newDriver || OldConversionsFlag.IsEnabled);
            if (newDriver)
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChar(0)).ErrorCode);

            if (newDriver && !copiesNothing)
            {
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetChars(0, 0, null, 0, 0)).ErrorCode);
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetBytes(0, 0, null, 0, 0)).ErrorCode);
                Assert.Equal(270003, Assert.Throws<SnowflakeDataConversionException>(() => reader.GetStream(0)).ErrorCode);
                return;
            }

            if (ResultFormatLane.IsJson)
            {
                Assert.Throws<NullReferenceException>(() => reader.GetChar(0));
                Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
                Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
                return;
            }

            if (!newDriver)
                Assert.Throws<InvalidCastException>(() => reader.GetChar(0));

            Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetChars(0, 0, new char[1], 0, 1));
            Assert.Throws<ArgumentException>(() => reader.GetChars(0, 1, new char[1], 0, 1));
            Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
            Assert.Equal(0L, reader.GetBytes(0, 0, new byte[1], 0, 1));
            Assert.Throws<ArgumentException>(() => reader.GetBytes(0, 1, new byte[1], 0, 1));
            using var stream = reader.GetStream(0);
            Assert.Equal(-1, stream.ReadByte());
        }, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DataReaderConversionTest : DataReaderConversionTestBase
{
    public DataReaderConversionTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
        Skip.OnOldDriver("BD#reader-conversion-failures-throw-invalid-data-conversion", "the old driver has no default conversions");
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DataReaderOldConversionsTest : DataReaderConversionTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public DataReaderOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
