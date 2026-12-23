using System.Data.Common;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E;

[Trait("Category", "E2E")]
public class PutGetSourceCompressionTest : IClassFixture<ITFixture>
{
    protected readonly ITestOutputHelper Output;
    protected readonly ITFixture Fixture;

    private const string UncompressedFileName = "test_data.csv";
    private const string UnsupportedFileName = "test_data.csv.xz";
    private const int PutSourceColumn = 0;
    private const int PutTargetColumn = 1;
    private const int PutSourceCompressionColumn = 4;
    private const int PutTargetCompressionColumn = 5;
    private const int PutStatusColumn = 6;
    private const int NewDriverInternalErrorCode = 270001;

    public PutGetSourceCompressionTest(ITFixture fixture, ITestOutputHelper output)
    {
        Fixture = fixture;
        Output = output;
    }

    // Scenario: should auto-detect standard compression types when SOURCE_COMPRESSION set to AUTO_DETECT
    [SnowflakeTheory]
    [InlineData("gzip", "test_data.csv.gz")]
    [InlineData("bzip2", "test_data.csv.bz2")]
    [InlineData("brotli", "test_data.csv.br")]
    [InlineData("zstd", "test_data.csv.zst")]
    [InlineData("deflate", "test_data.csv.deflate")]
    public async Task ShouldAutoDetectStandardCompressionTypesWhenSourceCompressionSetToAutoDetectAsync(string compressionLabel, string fileName)
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And File with standard type (GZIP, BZIP2, BROTLI, ZSTD, DEFLATE)
        var filePath = CompressionDataPath(fileName);

        // When File is uploaded with SOURCE_COMPRESSION set to AUTO_DETECT
        var row = await PutAsync(connection, stageName, filePath, "SOURCE_COMPRESSION=AUTO_DETECT", ct).ConfigureAwait(false);

        if (BehaviorDifference.OldDriverOnly("BD#put-get-source-compression-auto-detect"))
        {
            AssertPutRow(row, fileName, "none", $"{fileName}.gz", "gzip");
            return;
        }

        // Then Target compression has correct type and all PUT results are correct
        AssertPutRow(row, fileName, compressionLabel, fileName, compressionLabel);
    }

    // Scenario: should upload compressed files with SOURCE_COMPRESSION set to explicit types
    [SnowflakeTheory]
    [InlineData("GZIP", "gzip", "test_data.csv.gz")]
    [InlineData("BZIP2", "bzip2", "test_data.csv.bz2")]
    [InlineData("BROTLI", "brotli", "test_data.csv.br")]
    [InlineData("ZSTD", "zstd", "test_data.csv.zst")]
    [InlineData("DEFLATE", "deflate", "test_data.csv.deflate")]
    [InlineData("RAW_DEFLATE", "raw_deflate", "test_data.csv.raw_deflate")]
    public async Task ShouldUploadCompressedFilesWithSourceCompressionSetToExplicitTypesAsync(string compression, string compressionLabel, string fileName)
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And File with standard type (GZIP, BZIP2, BROTLI, ZSTD, DEFLATE, RAW_DEFLATE)
        var filePath = CompressionDataPath(fileName);

        // When File is uploaded with SOURCE_COMPRESSION set to explicit type
        var row = await PutAsync(connection, stageName, filePath, $"SOURCE_COMPRESSION={compression}", ct).ConfigureAwait(false);

        // Then Target compression has correct type and all PUT results are correct
        AssertPutRow(row, fileName, compressionLabel, fileName, compressionLabel);
    }

    // Scenario: should not compress file when SOURCE_COMPRESSION set to AUTO_DETECT and AUTO_COMPRESS set to FALSE
    [SnowflakeFact]
    public async Task ShouldNotCompressFileWhenSourceCompressionSetToAutoDetectAndAutoCompressSetToFalseAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And Uncompressed file
        var filePath = CompressionDataPath(UncompressedFileName);

        // When File is uploaded with SOURCE_COMPRESSION set to AUTO_DETECT and AUTO_COMPRESS set to FALSE
        var row = await PutAsync(connection, stageName, filePath, "SOURCE_COMPRESSION=AUTO_DETECT AUTO_COMPRESS=FALSE", ct).ConfigureAwait(false);

        // Then File is not compressed
        AssertPutRow(row, UncompressedFileName, "none", UncompressedFileName, "none");
    }

    // Scenario: should not compress file when SOURCE_COMPRESSION set to NONE and AUTO_COMPRESS set to FALSE
    [SnowflakeFact]
    public async Task ShouldNotCompressFileWhenSourceCompressionSetToNoneAndAutoCompressSetToFalseAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And Uncompressed file
        var filePath = CompressionDataPath(UncompressedFileName);

        // When File is uploaded with SOURCE_COMPRESSION set to NONE and AUTO_COMPRESS set to FALSE
        var row = await PutAsync(connection, stageName, filePath, "SOURCE_COMPRESSION=NONE AUTO_COMPRESS=FALSE", ct).ConfigureAwait(false);

        // Then File is not compressed
        AssertPutRow(row, UncompressedFileName, "none", UncompressedFileName, "none");
    }

    // Scenario: should compress uncompressed file when SOURCE_COMPRESSION set to AUTO_DETECT and AUTO_COMPRESS set to TRUE
    [SnowflakeFact]
    public async Task ShouldCompressUncompressedFileWhenSourceCompressionSetToAutoDetectAndAutoCompressSetToTrueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And Uncompressed file
        var filePath = CompressionDataPath(UncompressedFileName);

        // When File is uploaded with SOURCE_COMPRESSION set to AUTO_DETECT and AUTO_COMPRESS set to TRUE
        var row = await PutAsync(connection, stageName, filePath, "SOURCE_COMPRESSION=AUTO_DETECT AUTO_COMPRESS=TRUE", ct).ConfigureAwait(false);

        // Then Target compression has GZIP type and all PUT results are correct
        AssertPutRow(row, UncompressedFileName, "none", $"{UncompressedFileName}.gz", "gzip");
    }

    // Scenario: should compress uncompressed file when SOURCE_COMPRESSION set to NONE and AUTO_COMPRESS set to TRUE
    [SnowflakeFact]
    public async Task ShouldCompressUncompressedFileWhenSourceCompressionSetToNoneAndAutoCompressSetToTrueAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And Uncompressed file
        var filePath = CompressionDataPath(UncompressedFileName);

        // When File is uploaded with SOURCE_COMPRESSION set to NONE and AUTO_COMPRESS set to TRUE
        var row = await PutAsync(connection, stageName, filePath, "SOURCE_COMPRESSION=NONE AUTO_COMPRESS=TRUE", ct).ConfigureAwait(false);

        // Then Target compression has GZIP type and all PUT results are correct
        AssertPutRow(row, UncompressedFileName, "none", $"{UncompressedFileName}.gz", "gzip");
    }

    // Scenario: should return error for unsupported compression type
    [SnowflakeFact]
    public async Task ShouldReturnErrorForUnsupportedCompressionTypeAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given Snowflake client is logged in
        using var connection = Fixture.Factory.Create(Output);
        await connection.OpenAsync(ct).ConfigureAwait(false);
        var stageName = await CreateTemporaryStageAsync(connection, ct).ConfigureAwait(false);

        // And File compressed with unsupported format
        var filePath = CompressionDataPath(UnsupportedFileName);

        // When File is uploaded with SOURCE_COMPRESSION set to AUTO_DETECT
        using var command = connection.CreateCommand();
        command.CommandText = PutSql(stageName, filePath, "SOURCE_COMPRESSION=AUTO_DETECT");

        if (BehaviorDifference.OldDriverOnly("BD#put-get-unsupported-source-compression"))
        {
            using var reader = command.ExecuteReader();
            var row = await ReadSingleRowAsync(reader, ct).ConfigureAwait(false);
            AssertPutRow(row, UnsupportedFileName, "none", $"{UnsupportedFileName}.gz", "gzip");
            return;
        }

        // Then Unsupported compression error is thrown
        DbExceptionAssert.Throws(() => command.ExecuteReader(), errorCode: NewDriverInternalErrorCode, messageContains: "Unsupported compression type: XZ");

        // And Nothing is uploaded
        using var list = connection.CreateCommand();
        list.CommandText = $"LIST @{stageName}";
        using var listReader = list.ExecuteReader();
        Assert.False(await listReader.ReadAsync(ct).ConfigureAwait(false), "Expected an empty stage after the failed PUT");
    }

    private static async Task<string> CreateTemporaryStageAsync(ISnowflakeDbConnection connection, CancellationToken cancellationToken)
    {
        var stageName = $"TEST_PUT_GET_SOURCE_COMPRESSION_{Guid.NewGuid():N}".ToUpperInvariant();
        using var command = connection.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        await command.ExecuteNonQueryAsync(cancellationToken).ConfigureAwait(false);
        return stageName;
    }

    private static async Task<object[]> PutAsync(ISnowflakeDbConnection connection, string stageName, string filePath, string options, CancellationToken cancellationToken)
    {
        using var command = connection.CreateCommand();
        command.CommandText = PutSql(stageName, filePath, options);
        using var reader = command.ExecuteReader();
        return await ReadSingleRowAsync(reader, cancellationToken).ConfigureAwait(false);
    }

    private static async Task<object[]> ReadSingleRowAsync(DbDataReader reader, CancellationToken cancellationToken)
    {
        Assert.True(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected a PUT result row");
        var row = new object[reader.FieldCount];
        reader.GetValues(row);
        Assert.False(await reader.ReadAsync(cancellationToken).ConfigureAwait(false), "Expected exactly one PUT result row");
        return row;
    }

    private static void AssertPutRow(object[] row, string sourceName, string sourceCompression, string targetName, string targetCompression)
    {
        Assert.Equal(sourceName, row[PutSourceColumn]);
        Assert.Equal(targetName, row[PutTargetColumn]);
        Assert.Equal(sourceCompression, row[PutSourceCompressionColumn]);
        Assert.Equal(targetCompression, row[PutTargetCompressionColumn]);
        Assert.Equal("UPLOADED", row[PutStatusColumn]);
    }

    private static string PutSql(string stageName, string filePath, string options) =>
        $"PUT '{FileUri(filePath)}' @{stageName} {options}";

    private static string CompressionDataPath(string fileName)
    {
        for (var directory = new DirectoryInfo(AppContext.BaseDirectory); directory is not null; directory = directory.Parent)
        {
            var candidate = Path.Combine(directory.FullName, "tests", "test_data", "generated_test_data", "compression", fileName);
            if (File.Exists(candidate))
                return candidate;
        }

        throw new FileNotFoundException($"Compression test data file {fileName} not found above {AppContext.BaseDirectory}");
    }

    private static string FileUri(string path) => $"file://{path.Replace('\\', '/')}";
}
