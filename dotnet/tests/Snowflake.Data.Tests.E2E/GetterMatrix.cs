extern alias OldDriver;

using System.Data.Common;
using Snowflake.Data.Client;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Tests;
using Snowflake.Data.Tests.Compatibility;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Shared assertions for one-row getter matrices. A test calls <see cref="OnRowAsync"/> with the
/// select-list expressions.
/// </summary>
internal static class GetterMatrix
{
    private const int InvalidDataConversion = 270003;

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

    /// <summary>
    /// The new driver throws <see cref="SnowflakeDataConversionException"/> 270003, with the old-conversions flag on
    /// or off. The old driver throws <paramref name="oldJson"/> or <paramref name="oldArrow"/> for the lane in
    /// <see cref="ResultFormatLane.IsJson"/>, and is skipped when that is not a Snowflake 270003 error.
    /// </summary>
    internal static void AssertFails(Action read, Type oldJson, Type oldArrow, int? oldErrorCode = null)
    {
        if (BehaviorDifference.NewDriverOnly("BD#reader-conversion-failures-throw-invalid-data-conversion"))
        {
            Assert.Equal(InvalidDataConversion, Assert.Throws<SnowflakeDataConversionException>(read).ErrorCode);
            return;
        }

        var expected = ResultFormatLane.IsJson ? oldJson : oldArrow;
        var expectedCode = oldErrorCode ?? InvalidDataConversion;
        if (expected != typeof(OldSnowflakeDbException) || expectedCode != InvalidDataConversion)
            Skip.OnOldDriver(
                "BD#reader-conversion-failures-throw-invalid-data-conversion",
                $"the old driver throws {expected.Name} for this result format");

        var error = Assert.Throws<OldSnowflakeDbException>(read);
        Assert.Equal(expectedCode, error.ErrorCode);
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
}
