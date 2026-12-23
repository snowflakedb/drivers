using System.Data;
using System.Data.Common;
using System.Text;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E;

public abstract class DateOutputFormatConversionTestBase : IClassFixture<ITFixture>
{
    private const string Date = "'2013-05-17'::DATE";

    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected DateOutputFormatConversionTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    private static bool RendersSnowflakeFormat =>
        BehaviorDifference.NewDriverOnly("BD#date-get-string-output-format") && !OldConversionsFlag.IsEnabled;

    private static bool OldConversions =>
        !BehaviorDifference.NewDriverOnly("BD#reader-conversions-work-for-both-result-formats") || OldConversionsFlag.IsEnabled;

    private static bool CopiesGetString =>
        BehaviorDifference.NewDriverOnly("BD#date-copy-getters-follow-get-string") && !OldConversionsFlag.IsEnabled;

    public static TheoryData<string, string, string> DateOutputFormats() => new()
    {
        { "YYYY-MM-DD", "2013-05-17", "2013-05-17" },
        { "MM/DD/YYYY", "05/17/2013", "05.17.2013" },
        { "DD.MM.YYYY", "17.05.2013", "17.05.2013" },
        { "DD-MON-YYYY", "17-May-2013", "17-5ON-2013" },
        { "MMMM DD, YYYY DY", "May 17, 2013 Fri", "Mai 17, 2013 1713" },
    };

    // Given DATE_OUTPUT_FORMAT set with ALTER SESSION through ExecuteNonQuery and the de-DE culture
    // When a DATE is read with GetString and GetTextReader on the same connection
    // Then the text is the date in that format, and the previous driver maps the format to a .NET format in the current culture
    [SnowflakeTheory]
    [MemberData(nameof(DateOutputFormats))]
    public async Task GetStringFollowsTheDateOutputFormatSetWithExecuteNonQueryAsync(string format, string expected, string oldExpected)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        await ExecuteNonQueryAsync(connection, $"ALTER SESSION SET DATE_OUTPUT_FORMAT = '{format}'", ct).ConfigureAwait(false);

        var text = await InCultureAsync("de-DE", token => ReadDateAsync(connection, token), ct).ConfigureAwait(false);

        Assert.Equal(RendersSnowflakeFormat ? expected : oldExpected, text.String);
        Assert.Equal(text.String, text.TextReader);
    }

    // Given DATE_OUTPUT_FORMAT set with ALTER SESSION through ExecuteReader
    // When a DATE is read with GetString on the same connection
    // Then the text is the date in that format
    [SnowflakeFact]
    public async Task GetStringFollowsTheDateOutputFormatSetWithExecuteReaderAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        using (var alter = connection.CreateCommand())
        {
            alter.CommandText = "ALTER SESSION SET DATE_OUTPUT_FORMAT = 'DD-MON-YYYY'";
            using var alterReader = await alter.ExecuteReaderAsync(ct).ConfigureAwait(false);
            Assert.True(await alterReader.ReadAsync(ct).ConfigureAwait(false));
        }

        var text = await InCultureAsync("en-US", token => ReadDateAsync(connection, token), ct).ConfigureAwait(false);

        Assert.Equal(RendersSnowflakeFormat ? "17-May-2013" : "17-5ON-2013", text.String);
    }

    // Given DATE_OUTPUT_FORMAT set with ALTER SESSION to YYYY'MM, whose mapped .NET format has an unmatched quote
    // When a DATE is read with GetString on the same connection
    // Then the new driver renders the quote as text in both modes, and the previous driver throws FormatException
    [SnowflakeFact]
    public async Task GetStringRendersAFormatThatIsNotAValidDotNetFormatOnlyOnTheNewDriverAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        await ExecuteNonQueryAsync(connection, "ALTER SESSION SET DATE_OUTPUT_FORMAT = 'YYYY''MM'", ct).ConfigureAwait(false);

        if (BehaviorDifference.NewDriverOnly("BD#date-get-string-output-format"))
        {
            var text = await InCultureAsync("en-US", token => ReadDateAsync(connection, token), ct).ConfigureAwait(false);
            Assert.Equal("2013'05", text.String);
        }
        else
        {
            await Assert.ThrowsAsync<FormatException>(() => InCultureAsync("en-US", token => ReadDateAsync(connection, token), ct)).ConfigureAwait(false);
        }
    }

    // Given DATE_OUTPUT_FORMAT set with ALTER SESSION and then unset
    // When a DATE is read with GetString after each statement on the same connection
    // Then the text follows the set format, and the default YYYY-MM-DD after UNSET
    [SnowflakeFact]
    public async Task GetStringIsTheDefaultFormatAgainAfterTheDateOutputFormatIsUnsetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        await ExecuteNonQueryAsync(connection, "ALTER SESSION SET DATE_OUTPUT_FORMAT = 'DD.MM.YYYY'", ct).ConfigureAwait(false);
        var whileSet = await InCultureAsync("en-US", token => ReadDateAsync(connection, token), ct).ConfigureAwait(false);

        await ExecuteNonQueryAsync(connection, "ALTER SESSION UNSET DATE_OUTPUT_FORMAT", ct).ConfigureAwait(false);
        var afterUnset = await InCultureAsync("en-US", token => ReadDateAsync(connection, token), ct).ConfigureAwait(false);

        Assert.Equal("17.05.2013", whileSet.String);
        Assert.Equal("2013-05-17", afterUnset.String);
    }

    // Given a multi-statement batch that changes DATE_OUTPUT_FORMAT between two SELECTs
    // When each DATE result is read with GetString
    // Then every result has the format that was in effect when its statement ran
    [SnowflakeTheory]
    [InlineData("SELECT {d}; ALTER SESSION SET DATE_OUTPUT_FORMAT = 'MM/DD/YYYY'; SELECT {d}", 3, "2013-05-17", "05/17/2013")]
    [InlineData("ALTER SESSION SET DATE_OUTPUT_FORMAT = 'DD.MM.YYYY'; SELECT {d}; ALTER SESSION SET DATE_OUTPUT_FORMAT = 'MM/DD/YYYY'; SELECT {d}", 4, "17.05.2013", "05/17/2013")]
    public async Task GetStringFollowsTheFormatOfEachStatementOfABatchAsync(string batch, short statements, string first, string second)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);

        var texts = await InCultureAsync("en-US", token => ReadBatchAsync(connection, batch.Replace("{d}", $"{Date} AS D"), statements, token), ct).ConfigureAwait(false);

        Assert.Equal([first, second], texts);
    }

    // Given DATE_OUTPUT_FORMAT set to MM/DD/YYYY and the de-DE culture
    // When GetChars, GetBytes, GetChar and GetValue read a DATE
    // Then the new driver's copy getters return the GetString text and GetChar fails, the previous driver's JSON conversion copies the day count and takes the first character of the text, its Arrow conversion copies the de-DE DateTime and fails GetChar, and GetValue is the date at midnight
    [SnowflakeFact]
    public async Task CopyGettersAndGetCharFollowThePreviousDriverWithAFormatSetAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        await ExecuteNonQueryAsync(connection, "ALTER SESSION SET DATE_OUTPUT_FORMAT = 'MM/DD/YYYY'", ct).ConfigureAwait(false);

        await InCultureAsync("de-DE", async token =>
        {
            using var command = connection.CreateCommand();
            command.CommandText = $"SELECT {Date}";
            using var reader = await command.ExecuteReaderAsync(token).ConfigureAwait(false);
            Assert.True(await reader.ReadAsync(token).ConfigureAwait(false));
            AssertCopyGettersAndGetChar(reader);
            return true;
        }, ct).ConfigureAwait(false);
    }

    private static void AssertCopyGettersAndGetChar(DbDataReader reader)
    {
        var oldArrow = !ResultFormatLane.IsJson && OldConversions;
        var oldJson = ResultFormatLane.IsJson && OldConversions;
        var copied = CopiesGetString ? "05/17/2013" : ResultFormatLane.IsJson ? "15842" : "17.05.2013 00:00:00";

        GetterMatrix.AssertChars(reader, 0, copied);
        GetterMatrix.AssertBytes(reader, 0, oldArrow ? Encoding.ASCII.GetBytes(copied) : Encoding.UTF8.GetBytes(copied));
        if (oldJson)
            Assert.Equal('0', reader.GetChar(0));
        else
            GetterMatrix.AssertFails(() => reader.GetChar(0), typeof(InvalidCastException), typeof(InvalidCastException));
        var value = Assert.IsType<DateTime>(reader.GetValue(0));
        Assert.Equal(new DateTime(2013, 5, 17, 0, 0, 0, DateTimeKind.Unspecified), value);
        Assert.Equal(DateTimeKind.Unspecified, value.Kind);
    }

    private static async Task<List<string?>> ReadBatchAsync(ISnowflakeDbConnection connection, string sql, short statements, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        var count = command.CreateParameter();
        count.ParameterName = "MULTI_STATEMENT_COUNT";
        count.DbType = DbType.Int16;
        count.Value = statements;
        command.Parameters.Add(count);
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
        var texts = new List<string?>();
        do
        {
            if (reader.GetName(0) != "D")
                continue;
            Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
            texts.Add(reader.GetString(0));
        }
        while (await reader.NextResultAsync(ct).ConfigureAwait(false));
        return texts;
    }

    private static async Task<(string? String, string TextReader)> ReadDateAsync(ISnowflakeDbConnection connection, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = $"SELECT {Date}";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false));
        var text = reader.GetString(0);
        using var textReader = reader.GetTextReader(0);
        return (text, textReader.ReadToEnd());
    }

    private static async Task ExecuteNonQueryAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private static async Task<T> InCultureAsync<T>(string culture, Func<CancellationToken, Task<T>> read, CancellationToken ct)
    {
        using var _ = CultureScope.Set(culture);
        return await read(ct).ConfigureAwait(false);
    }

    private async Task<ISnowflakeDbConnection> OpenAsync(CancellationToken ct)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();
        return connection;
    }
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DateOutputFormatConversionTest : DateOutputFormatConversionTestBase
{
    public DateOutputFormatConversionTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class DateOutputFormatConversionOldConversionsTest : DateOutputFormatConversionTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public DateOutputFormatConversionOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
