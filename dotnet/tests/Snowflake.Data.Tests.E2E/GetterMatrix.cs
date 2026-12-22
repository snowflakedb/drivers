extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.Numerics;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Client;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Shared assertions for one-row getter matrices. A test calls <see cref="OnRowAsync"/> with the
/// select-list expressions.
/// </summary>
internal static class GetterMatrix
{
    private const int InvalidDataConversion = 270003;
    private const int StructuredTypeRead = 270062;

    /// <summary>
    /// Opens a connection, runs <c>SELECT </c> plus <paramref name="selectList"/>, and calls
    /// <paramref name="assert"/> with the reader on the first row. The connection, command, and
    /// reader are disposed after <paramref name="assert"/> returns. The command stays alive until
    /// then, because disposing it disposes the statement.
    /// </summary>
    internal static async Task OnRowAsync(
        ITFixture fixture,
        ITestOutputHelper output,
        string selectList,
        Action<DbDataReader> assert,
        CancellationToken cancellationToken = default)
    {
        if (cancellationToken == CancellationToken.None)
            cancellationToken = TestContext.Current.CancellationToken;

        using var connection = fixture.Factory.Create(output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        using var command = connection.CreateCommand();
        command.CommandText = "SELECT " + selectList;
        using var reader = await command.ExecuteReaderAsync(cancellationToken).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false));
        assert(reader);
    }

    /// <summary>Opens a connection that the caller disposes.</summary>
    internal static async Task<ISnowflakeDbConnection> OpenAsync(
        ITFixture fixture,
        ITestOutputHelper output,
        CancellationToken cancellationToken)
    {
        var connection = fixture.Factory.Create(output);
        await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
        return connection;
    }

    /// <summary>
    /// <see cref="OnRowAsync"/> with <see cref="CultureInfo.CurrentCulture"/> set to <paramref name="culture"/>
    /// while the row is read.
    /// </summary>
    internal static Task OnRowInCultureAsync(
        ITFixture fixture,
        ITestOutputHelper output,
        string culture,
        string selectList,
        Action<DbDataReader> assert,
        CancellationToken cancellationToken) =>
        OnRowInCultureAsync(fixture, output, CultureInfo.GetCultureInfo(culture), selectList, assert, cancellationToken);

    /// <inheritdoc cref="OnRowInCultureAsync(ITFixture, ITestOutputHelper, string, string, Action{DbDataReader}, CancellationToken)"/>
    internal static async Task OnRowInCultureAsync(
        ITFixture fixture,
        ITestOutputHelper output,
        CultureInfo culture,
        string selectList,
        Action<DbDataReader> assert,
        CancellationToken cancellationToken)
    {
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = culture;
        try
        {
            await OnRowAsync(fixture, output, selectList, assert, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    /// <summary>Runs <paramref name="read"/> with <see cref="CultureInfo.CurrentCulture"/> set to <paramref name="culture"/>.</summary>
    internal static T InCulture<T>(CultureInfo culture, Func<T> read)
    {
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = culture;
        try
        {
            return read();
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    /// <summary>
    /// True on the old driver, and on the new driver while the old-conversions flag is on. A caller passes
    /// <c>BehaviorDifference.OldDriverOnly("BD#...")</c>, so the registry check sees the literal id.
    /// </summary>
    internal static bool OldValuesApply(bool oldDriverOnly) =>
        OldConversionsFlag.IsEnabled || oldDriverOnly;

    /// <summary>Calls <c>GetArray&lt;T&gt;</c> on whichever driver's reader this is.</summary>
    internal static T[]? ReadArray<T>(DbDataReader reader, int ordinal = 0) => reader is OldSnowflakeDbDataReader oldReader
        ? oldReader.GetArray<T>(ordinal)
        : Assert.IsType<SnowflakeDbDataReader>(reader).GetArray<T>(ordinal);

    /// <summary>
    /// The new driver throws <see cref="SnowflakeDataConversionException"/> 270003, with the old-conversions flag on
    /// or off. The old driver throws exactly <paramref name="oldJson"/> or <paramref name="oldArrow"/> for the lane in
    /// <see cref="ResultFormatLane.IsJson"/>. A Snowflake error from the old driver carries
    /// <paramref name="oldErrorCode"/>, 270003 when that is not given.
    /// </summary>
    internal static void AssertFails(Action read, Type oldJson, Type oldArrow, int? oldErrorCode = null)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(read).ErrorCode);
            return;
        }

        var error = Assert.Throws(ResultFormatLane.IsJson ? oldJson : oldArrow, read);
        if (error is OldSnowflakeDbException snowflakeError)
            Assert.Equal(oldErrorCode ?? InvalidDataConversion, snowflakeError.ErrorCode);
    }

    /// <summary>
    /// <paramref name="read"/> throws error code <paramref name="code"/> on both drivers. The old driver throws
    /// <see cref="OldSnowflakeDbException"/> and the new driver throws <see cref="SnowflakeDataConversionException"/>.
    /// </summary>
    internal static void AssertSnowflakeError(Action read, int code)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            Assert.Equal(code, Assert.Throws<OldSnowflakeDbException>(read).ErrorCode);
        else
            Assert.Equal(code, Assert.Throws<SnowflakeDataConversionException>(read).ErrorCode);
    }

    /// <summary>
    /// <see cref="DbDataReader.GetBytes"/> for <paramref name="expected"/>: a null buffer returns the length
    /// and ignores the offset, a buffer copies the bytes, offset 1 into buffer offset 1 copies two bytes when
    /// the value has at least three, an offset at the end returns 0, and an offset past the end throws
    /// <see cref="ArgumentException"/>. <see cref="DbDataReader.GetStream"/> returns the same bytes.
    /// </summary>
    internal static void AssertBytes(DbDataReader reader, int ordinal, byte[] expected)
    {
        Assert.Equal(expected.LongLength, reader.GetBytes(ordinal, 0, null, 0, 0));
        Assert.Equal(expected.LongLength, reader.GetBytes(ordinal, expected.LongLength + 5, null, 0, 0));

        var all = new byte[expected.Length];
        Assert.Equal(expected.LongLength, reader.GetBytes(ordinal, 0, all, 0, all.Length));
        Assert.Equal(expected, all);

        if (expected.Length >= 3)
        {
            var slice = new byte[3];
            Assert.Equal(2L, reader.GetBytes(ordinal, 1, slice, 1, 2));
            Assert.Equal(0, slice[0]);
            Assert.Equal(expected[1], slice[1]);
            Assert.Equal(expected[2], slice[2]);
        }

        var tail = new byte[1];
        Assert.Equal(0L, reader.GetBytes(ordinal, expected.Length, tail, 0, tail.Length));
        Assert.Throws<ArgumentException>(() => reader.GetBytes(ordinal, expected.LongLength + 1, tail, 0, tail.Length));

        using var stream = reader.GetStream(ordinal);
        using var copy = new MemoryStream();
        stream.CopyTo(copy);
        Assert.Equal(expected, copy.ToArray());
    }

    /// <summary>
    /// <see cref="DbDataReader.GetChars"/> for <paramref name="expected"/>, with the same offsets as
    /// <see cref="AssertBytes"/>. <see cref="DbDataReader.GetTextReader"/> is asserted next to <c>GetString</c>
    /// in the test, not here.
    /// </summary>
    internal static void AssertChars(DbDataReader reader, int ordinal, string expected)
    {
        Assert.Equal(expected.Length, (int)reader.GetChars(ordinal, 0, null, 0, 0));
        Assert.Equal(expected.Length, (int)reader.GetChars(ordinal, expected.Length + 5, null, 0, 0));

        var all = new char[expected.Length];
        Assert.Equal(expected.Length, (int)reader.GetChars(ordinal, 0, all, 0, all.Length));
        Assert.Equal(expected.ToCharArray(), all);

        if (expected.Length >= 3)
        {
            var slice = new char[3];
            Assert.Equal(2L, reader.GetChars(ordinal, 1, slice, 1, 2));
            Assert.Equal('\0', slice[0]);
            Assert.Equal(expected[1], slice[1]);
            Assert.Equal(expected[2], slice[2]);
        }

        var tail = new char[1];
        Assert.Equal(0L, reader.GetChars(ordinal, expected.Length, tail, 0, tail.Length));
        Assert.Throws<ArgumentException>(() => reader.GetChars(ordinal, expected.Length + 1L, tail, 0, tail.Length));
    }

    /// <summary>
    /// <c>GetString</c> and <c>GetTextReader</c> on a column 0 read as BINARY. The new driver's default returns
    /// <paramref name="hex"/>. Old values return <paramref name="hex"/> on a JSON result and <c>System.Byte[]</c> on an
    /// Arrow result.
    /// </summary>
    internal static void AssertBinaryText(DbDataReader reader, string hex)
    {
        var expected = (BehaviorDifference.NewDriverOnly("BD#binary-get-string-hex") && !OldConversionsFlag.IsEnabled) || ResultFormatLane.IsJson
            ? hex
            : "System.Byte[]";
        Assert.Equal(expected, reader.GetString(0));
        using var text = reader.GetTextReader(0);
        Assert.Equal(expected, text.ReadToEnd());
    }

    /// <summary>
    /// <see cref="AssertChars"/> on a column 0 read as BINARY. The new driver's default copies <paramref name="hex"/>.
    /// Old values copy <paramref name="utf8"/> on a JSON result and <paramref name="arrow"/> on an Arrow result.
    /// </summary>
    internal static void AssertBinaryChars(DbDataReader reader, string hex, string utf8, string arrow)
    {
        if (BehaviorDifference.NewDriverOnly("BD#binary-get-chars-hex") && !OldConversionsFlag.IsEnabled)
            AssertChars(reader, 0, hex);
        else
            AssertChars(reader, 0, ResultFormatLane.IsJson ? utf8 : arrow);
    }

    /// <summary>
    /// A getter that parses the hex text of a BINARY value. The new driver throws 270003 unless old values apply to a
    /// JSON result and <paramref name="oldJsonThrows"/> is false. Otherwise an Arrow result throws
    /// <see cref="InvalidCastException"/> and a JSON result runs <paramref name="oldJson"/>.
    /// </summary>
    internal static void AssertHexNumber<T>(Func<T> read, Action oldJson, bool oldJsonThrows = false)
    {
        if (BehaviorDifference.NewDriverOnly("BD#binary-hex-text-not-a-number")
            && !(OldConversionsFlag.IsEnabled && ResultFormatLane.IsJson && !oldJsonThrows))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(() => read()).ErrorCode);
            return;
        }

        if (!ResultFormatLane.IsJson)
        {
            Assert.Throws<InvalidCastException>(() => read());
            return;
        }

        oldJson();
    }

    /// <summary>
    /// The <see cref="decimal"/> Apache Arrow's <see cref="Decimal128Array"/> returns for <paramref name="digits"/> at
    /// <paramref name="scale"/>, which is what an old Arrow result holds. Above scale 28 it depends on the runtime.
    /// </summary>
    internal static decimal ArrowDecimal(string digits, int scale)
    {
        var coefficient = BigInteger.Parse(digits.Replace(".", string.Empty), CultureInfo.InvariantCulture);
        var raw = coefficient.ToByteArray();
        var sign = coefficient.Sign < 0 ? (byte)0xFF : (byte)0x00;
        var bytes = new byte[16];
        for (var b = 0; b < bytes.Length; b++)
            bytes[b] = b < raw.Length ? raw[b] : sign;

        var data = new ArrayData(new Decimal128Type(38, scale), 1, 0, 0, [ArrowBuffer.Empty, new ArrowBuffer(bytes)]);
        return new Decimal128Array(data).GetValue(0) ?? throw new InvalidOperationException("Apache Arrow returned no decimal.");
    }

    /// <summary>
    /// <see cref="DbDataReader.GetBytes"/> for <paramref name="expected"/> from every offset with every length up to one
    /// past the end, into a buffer at offset 1. Each call copies the part that fits and leaves the rest of the buffer
    /// untouched.
    /// </summary>
    internal static void AssertByteWindows(DbDataReader reader, int ordinal, byte[] expected)
    {
        for (var offset = 0; offset <= expected.Length; offset++)
        {
            for (var length = 0; length <= expected.Length + 1; length++)
            {
                var count = Math.Min(length, expected.Length - offset);
                var buffer = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                Assert.Equal(count, reader.GetBytes(ordinal, offset, buffer, 1, length));
                var window = Enumerable.Repeat((byte)'#', length + 1).ToArray();
                System.Array.Copy(expected, offset, window, 1, count);
                Assert.Equal(window, buffer);
            }
        }
    }

    /// <summary>
    /// <see cref="DbDataReader.GetChars"/> for <paramref name="expected"/> from every offset with every length up to one
    /// past the end, into a buffer at offset 1, as <see cref="AssertByteWindows"/> does for bytes.
    /// </summary>
    internal static void AssertCharWindows(DbDataReader reader, int ordinal, string expected)
    {
        for (var offset = 0; offset <= expected.Length; offset++)
        {
            for (var length = 0; length <= expected.Length + 1; length++)
            {
                var count = Math.Min(length, expected.Length - offset);
                var buffer = Enumerable.Repeat('#', length + 1).ToArray();
                Assert.Equal(count, reader.GetChars(ordinal, offset, buffer, 1, length));
                var window = Enumerable.Repeat('#', length + 1).ToArray();
                expected.CopyTo(offset, window, 1, count);
                Assert.Equal(window, buffer);
            }
        }
    }

    /// <summary>
    /// The copy getters on a NULL in column 0 of a column read as text. Where old values apply to an Arrow result,
    /// they copy nothing as <see cref="AssertArrowNullCopiesNothing"/> describes. Otherwise the new driver throws
    /// 270003 and the old driver throws <see cref="InvalidCastException"/>.
    /// </summary>
    internal static void AssertTextNullCopies(DbDataReader reader)
    {
        if (!ResultFormatLane.IsJson && (OldConversionsFlag.IsEnabled || BehaviorDifference.OldDriverOnly("BD#reader-copy-getters-on-null-throw")))
        {
            AssertArrowNullCopiesNothing(reader);
        }
        else if (BehaviorDifference.OldDriverOnly("BD#reader-copy-getters-on-null-throw"))
        {
            Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, null, 0, 0));
            Assert.Throws<InvalidCastException>(() => reader.GetBytes(0, 0, new byte[1], 0, 1));
            Assert.Throws<InvalidCastException>(() => reader.GetChars(0, 0, new char[1], 0, 1));
            Assert.Throws<InvalidCastException>(() => reader.GetStream(0));
        }
        else
        {
            AssertSnowflakeError(() => reader.GetBytes(0, 0, null, 0, 0), InvalidDataConversion);
            AssertSnowflakeError(() => reader.GetChars(0, 0, null, 0, 0), InvalidDataConversion);
            AssertSnowflakeError(() => reader.GetBytes(0, 0, new byte[1], 0, 1), InvalidDataConversion);
            AssertSnowflakeError(() => reader.GetChars(0, 0, new char[1], 0, 1), InvalidDataConversion);
            AssertSnowflakeError(() => reader.GetStream(0), InvalidDataConversion);
        }
    }

    /// <summary>
    /// The copy getters on a NULL in column 0 copy nothing and leave the buffers unchanged, an offset of 1 throws
    /// <see cref="ArgumentException"/> for <c>dataOffset</c>, and <see cref="DbDataReader.GetStream"/> is empty.
    /// </summary>
    internal static void AssertArrowNullCopiesNothing(DbDataReader reader)
    {
        Assert.Equal(0L, reader.GetBytes(0, 0, null, 0, 0));
        Assert.Equal(0L, reader.GetChars(0, 0, null, 0, 0));
        var bytes = new byte[] { 7 };
        var chars = new[] { '#' };
        Assert.Equal(0L, reader.GetBytes(0, 0, bytes, 0, 1));
        Assert.Equal(0L, reader.GetChars(0, 0, chars, 0, 1));
        Assert.Equal(new byte[] { 7 }, bytes);
        Assert.Equal(new[] { '#' }, chars);
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => reader.GetBytes(0, 1, new byte[1], 0, 1)).ParamName);
        Assert.Equal("dataOffset", Assert.Throws<ArgumentException>(() => reader.GetChars(0, 1, new char[1], 0, 1)).ParamName);
        using var stream = reader.GetStream(0);
        Assert.Equal(0L, stream.Length);
        Assert.Equal(-1, stream.ReadByte());
    }

    /// <summary>
    /// <paramref name="read"/> throws error 270062 with the old driver's message, built from
    /// <paramref name="context"/> and <paramref name="detail"/>, on both drivers.
    /// </summary>
    internal static void AssertStructuredReadFails(Action read, string context, string detail)
    {
        var expectedMessage = $"Error: Failed to read structured type {context}. \\n : Error : {detail} SqlState: , VendorCode: 270062, QueryId: ";
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var error = Assert.Throws<OldSnowflakeDbException>(read);
            Assert.Equal(StructuredTypeRead, error.ErrorCode);
            Assert.Equal(expectedMessage, error.Message);
            return;
        }

        var exception = Assert.Throws<SnowflakeDataConversionException>(read);
        Assert.Equal(StructuredTypeRead, exception.ErrorCode);
        Assert.Null(exception.SqlState);
        Assert.Null(exception.InnerException);
        Assert.Equal(expectedMessage, exception.Message);
    }

    /// <summary>
    /// <c>GetTimeSpan</c> on column 0. It is a member of each driver's reader, not of <see cref="DbDataReader"/>.
    /// </summary>
    internal static void ReadTimeSpan(DbDataReader reader)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            oldReader.GetTimeSpan(0);
        else
            Assert.IsType<SnowflakeDbDataReader>(reader).GetTimeSpan(0);
    }

    /// <summary>Calls <paramref name="readOld"/> or <paramref name="readNew"/> with the driver's own reader.</summary>
    internal static void ReadStructured(
        DbDataReader reader,
        Action<OldSnowflakeDbDataReader> readOld,
        Action<SnowflakeDbDataReader> readNew)
    {
        if (reader is OldSnowflakeDbDataReader oldReader)
            readOld(oldReader);
        else
            readNew(Assert.IsType<SnowflakeDbDataReader>(reader));
    }
}
