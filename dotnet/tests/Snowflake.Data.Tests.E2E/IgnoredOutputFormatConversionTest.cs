using System.Globalization;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

public abstract class IgnoredOutputFormatConversionTestBase : IClassFixture<ITFixture>
{
    private readonly ITFixture _fixture;
    private readonly ITestOutputHelper _output;

    protected IgnoredOutputFormatConversionTestBase(ITFixture fixture, ITestOutputHelper output)
    {
        _fixture = fixture;
        _output = output;
    }

    public static TheoryData<string, string, string, string> IgnoredOutputFormats() => new()
    {
        { "TIME_OUTPUT_FORMAT", "HH12:MI AM", "'13:24:56.123'::TIME(3)", "01:24 PM" },
        { "TIMESTAMP_NTZ_OUTPUT_FORMAT", "DD.MM.YYYY HH24:MI", "'2013-05-17 13:24:56.123'::TIMESTAMP_NTZ(3)", "17.05.2013 13:24" },
        { "TIMESTAMP_LTZ_OUTPUT_FORMAT", "DD.MM.YYYY HH12:MI AM", "'2013-05-17 13:24:56.123'::TIMESTAMP_LTZ(3)", "17.05.2013 01:24 PM" },
        { "TIMESTAMP_TZ_OUTPUT_FORMAT", "DD.MM.YYYY HH24:MI TZH:TZM", "'2013-05-17 13:24:56.123 +02:00'::TIMESTAMP_TZ(3)", "17.05.2013 13:24 +02:00" },
        { "TIMESTAMP_OUTPUT_FORMAT", "YYYY/MM/DD HH24:MI TZH:TZM", "'2013-05-17 13:24:56.123 +02:00'::TIMESTAMP_TZ(3)", "2013/05/17 13:24 +02:00" },
        { "BINARY_OUTPUT_FORMAT", "BASE64", "TO_BINARY('ABCD', 'HEX')", "q80=" },
    };

    // Given a column and the same query read before any output format is set
    // When the session's output format parameter is set with ALTER SESSION and the server renders the column in that format
    // Then GetString, GetTextReader, GetValue and the column type are the same as before the parameter was set
    [SnowflakeTheory]
    [MemberData(nameof(IgnoredOutputFormats))]
    public async Task OutputFormatParameterDoesNotChangeTheColumnTextAsync(string parameter, string format, string column, string serverText)
    {
        var ct = TestContext.Current.CancellationToken;
        using var connection = await OpenAsync(ct).ConfigureAwait(false);
        var before = await ReadAsync(connection, column, ct).ConfigureAwait(false);

        await ExecuteNonQueryAsync(connection, $"ALTER SESSION SET {parameter} = '{format}'", ct).ConfigureAwait(false);
        var after = await ReadAsync(connection, column, ct).ConfigureAwait(false);

        Assert.Equal(serverText, after.ServerText);
        Assert.Equal(before.Column, after.Column);
    }

    private static async Task<(ColumnReads Column, string ServerText)> ReadAsync(ISnowflakeDbConnection connection, string column, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = $"SELECT {column}, TO_VARCHAR({column})";
        using var reader = await command.ExecuteReaderAsync(ct).ConfigureAwait(false);
        Assert.True(await reader.ReadAsync(ct).ConfigureAwait(false), "Expected one row");

        using var textReader = reader.GetTextReader(0);
        var reads = new ColumnReads(
            reader.GetDataTypeName(0),
            reader.GetFieldType(0).Name,
            reader.GetString(0),
            textReader.ReadToEnd(),
            Describe(reader.GetValue(0)));
        return (reads, reader.GetString(1));
    }

    private static string Describe(object value) => value switch
    {
        byte[] bytes => BitConverter.ToString(bytes).Replace("-", string.Empty),
        DateTime dateTime => dateTime.ToString("O", CultureInfo.InvariantCulture),
        DateTimeOffset dateTimeOffset => dateTimeOffset.ToString("O", CultureInfo.InvariantCulture),
        _ => Convert.ToString(value, CultureInfo.InvariantCulture)!,
    };

    private static async Task ExecuteNonQueryAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var command = connection.CreateCommand();
        command.CommandText = sql;
        await command.ExecuteNonQueryAsync(ct).ConfigureAwait(false);
    }

    private async Task<ISnowflakeDbConnection> OpenAsync(CancellationToken ct)
    {
        var connection = _fixture.Factory.Create(_output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        connection.PreventPooling();
        return connection;
    }

    private sealed record ColumnReads(string DataTypeName, string FieldType, string? String, string TextReader, string Value);
}

[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class IgnoredOutputFormatConversionTest : IgnoredOutputFormatConversionTestBase
{
    public IgnoredOutputFormatConversionTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }
}

[Collection(OldConversionsCollection.Name)]
[Trait("Category", "E2E")]
[Trait("Category", "Conversion")]
public sealed class IgnoredOutputFormatConversionOldConversionsTest : IgnoredOutputFormatConversionTestBase, IDisposable
{
    private readonly IDisposable _flag = OldConversionsFlag.Enable();

    public IgnoredOutputFormatConversionOldConversionsTest(ITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public void Dispose() => _flag.Dispose();
}
