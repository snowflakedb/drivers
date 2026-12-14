extern alias OldDriver;
using System.Data.Common;
using System.Globalization;
using System.IO.Compression;
using System.Text;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;
using NewQueryStatus = Snowflake.Data.QueryStatus;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using NewSnowflakeNotSupportedException = Snowflake.Data.Client.SnowflakeNotSupportedException;
using OldQueryStatus = OldDriver::Snowflake.Data.Core.QueryStatus;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbDataReader = OldDriver::Snowflake.Data.Client.SnowflakeDbDataReader;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

public sealed class SFPutFromMemoryTest : LiveE2ETestBase
{
    private const int SourceFileSizeOrdinal = 2;
    private const int DestinationFileNameOrdinal = 1;
    private const int DestinationFileSizeOrdinal = 3;
    private const int SourceCompressionTypeOrdinal = 4;
    private const int DestinationCompressionTypeOrdinal = 5;
    private const int ResultStatusOrdinal = 6;
    private const int ErrorDetailsOrdinal = 7;
    private const int UploadChunkSize = 8 * 1024 * 1024;
    private const int LargePayloadRows = 5_000_000;
    private const int LargePayloadRows32Bit = 1_000_000;
    private const int ClosedConnectionErrorCode = 270059;
    private const int SyntaxErrorCode = 1003;
    private const int InternalErrorCode = 270001;
    private const int ParameterBindingsNotSupportedErrorCode = 270078;
    private const int InvalidBindValueErrorCode = 2086;
    private const string SyntaxErrorSqlState = "42000";
    private const string InvalidBindValueSqlState = "22000";
    private static readonly string[] s_colData = ["FIRST", "SECOND", "THIRD"];

    public SFPutFromMemoryTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    public enum StageType
    {
        TABLE,
        NAMED
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED, true, 4)]
    [InlineData(StageType.NAMED, false, 4)]
    [InlineData(StageType.TABLE, true, 4)]
    [InlineData(StageType.TABLE, false, 4)]
    [InlineData(StageType.NAMED, true, 200)]
    [InlineData(StageType.NAMED, false, 200)]
    [InlineData(StageType.TABLE, true, 200)]
    [InlineData(StageType.TABLE, false, 200)]
    public async Task ShouldUploadCsvFromMemoryAsync(StageType stageType, bool autoCompress, int rows)
    {
        await PutFromMemoryAndVerifyRoundTripAsync(MakeCsvBytes(rows), stageType, autoCompress, expectCsvRoundTrip: true, 1, TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED)]
    [InlineData(StageType.TABLE)]
    public async Task ShouldUploadEmptyStreamWithoutAutoCompressAsync(StageType stageType)
    {
        await PutFromMemoryAndVerifyRoundTripAsync([], stageType, autoCompress: false, expectCsvRoundTrip: false, 1, TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED)]
    [InlineData(StageType.TABLE)]
    public async Task ShouldUploadEmptyStreamWithAutoCompressAsync(StageType stageType)
    {
        await PutFromMemoryAndVerifyRoundTripAsync([], stageType, autoCompress: true, expectCsvRoundTrip: false, 1, TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED, true)]
    [InlineData(StageType.NAMED, false)]
    [InlineData(StageType.TABLE, true)]
    [InlineData(StageType.TABLE, false)]
    public async Task ShouldUploadBinaryDataFromMemoryAsync(StageType stageType, bool autoCompress)
    {
        var binary = new byte[512];
        new Random(42).NextBytes(binary);
        await PutFromMemoryAndVerifyRoundTripAsync(binary, stageType, autoCompress, expectCsvRoundTrip: false, 1, TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED, true)]
    [InlineData(StageType.TABLE, false)]
    public async Task ShouldUploadLargePayloadFromMemoryAsync(StageType stageType, bool autoCompress)
    {
        var csv = MakeCsvBytes(Environment.Is64BitProcess ? LargePayloadRows : LargePayloadRows32Bit);
        await PutFromMemoryAndVerifyRoundTripAsync(csv, stageType, autoCompress, expectCsvRoundTrip: true, expectedFilesCount: 1, TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldUploadSubsequentStreamsToSameStageAsync()
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(StageType.NAMED, schemaName, tableName, stageName);

            var csv1 = MakeCsvBytes();
            string destFileName1;
            using (var cmd = conn.CreateCommand())
            {
                cmd.CommandText = $"PUT file://first.csv {stagePath} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
                using var reader = ExecutePutFromMemory(cmd, new MemoryStream(csv1));
                Assert.True(reader.Read());
                Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
                destFileName1 = reader.GetString(DestinationFileNameOrdinal);
            }

            var csv2 = MakeCsvBytes(8);
            string destFileName2;
            using (var cmd = conn.CreateCommand())
            {
                cmd.CommandText = $"PUT file://second.csv {stagePath} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
                using var reader = ExecutePutFromMemory(cmd, new MemoryStream(csv2));
                Assert.True(reader.Read());
                Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
                destFileName2 = reader.GetString(DestinationFileNameOrdinal);
            }

            Assert.NotEqual(destFileName1, destFileName2);
            VerifyFilesAreUploaded(conn, stagePath, 2);

            using (var cmd = conn.CreateCommand())
            {
                cmd.CommandText = $"TRUNCATE TABLE IF EXISTS {schemaName}.{tableName}";
                cmd.ExecuteNonQuery();
                cmd.CommandText = $"COPY INTO {schemaName}.{tableName} FROM {stagePath}/{destFileName1}";
                cmd.ExecuteNonQuery();
                cmd.CommandText = $"COPY INTO {schemaName}.{tableName} FROM {stagePath}/{destFileName2}";
                cmd.ExecuteNonQuery();
                cmd.CommandText = $"SELECT COUNT(*) FROM {schemaName}.{tableName}";
                Assert.Equal(12L, (long)cmd.ExecuteScalar()!);
            }

            CleanupStageFile(conn, stagePath, destFileName1);
            CleanupStageFile(conn, stagePath, destFileName2);
        }
        finally
        {
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    [SnowflakeTheory]
    [InlineData(StageType.NAMED, true)]
    [InlineData(StageType.NAMED, false)]
    [InlineData(StageType.TABLE, true)]
    [InlineData(StageType.TABLE, false)]
    public async Task ShouldDetectPreCompressedGzipStreamAsync(StageType stageType, bool autoCompress)
    {
        var gzipped = MakeGzipBytes(MakeCsvBytes());
        await PutFromMemoryAndVerifyUploadAsync(gzipped, stageType, autoCompress, expectedSourceCompression: GzipSourceCompression(autoCompress), TestContext.Current.CancellationToken)
            .ConfigureAwait(false);
    }

    [SnowflakeFact]
    public async Task ShouldKeepCallerStreamReadableAfterUploadAsync()
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        var data = MakeCsvBytes();
        var stream = new MemoryStream(data);
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(StageType.NAMED, schemaName, tableName, stageName);
            var fileName = $"{Guid.NewGuid():N}.csv";

            string destFileName;
            using (var cmd = conn.CreateCommand())
            {
                cmd.CommandText = $"PUT file://{fileName} {stagePath} AUTO_COMPRESS=TRUE OVERWRITE=TRUE";
                using var reader = ExecutePutFromMemory(cmd, stream);
                Assert.True(reader.Read());
                Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
                destFileName = reader.GetString(DestinationFileNameOrdinal);
            }

            stream.Position = 0;
            var readBack = new byte[stream.Length];
            var bytesRead = stream.Read(readBack, 0, readBack.Length);
            Assert.Equal(data.Length, bytesRead);
            Assert.Equal(data, readBack);

            CleanupStageFile(conn, stagePath, destFileName);
        }
        finally
        {
            stream.Dispose();
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldUploadCompressedFileSmallerThanOriginalAsync()
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        var csv = MakeCsvBytes(500);
        var stream = new MemoryStream(csv);
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(StageType.NAMED, schemaName, tableName, stageName);
            var fileName = $"{Guid.NewGuid():N}.csv";

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"PUT file://{fileName} {stagePath} AUTO_COMPRESS=TRUE OVERWRITE=TRUE";
            using var reader = ExecutePutFromMemory(cmd, stream);
            Assert.True(reader.Read());

            var srcSize = long.Parse(reader.GetString(SourceFileSizeOrdinal), CultureInfo.InvariantCulture);
            var destSize = long.Parse(reader.GetString(DestinationFileSizeOrdinal), CultureInfo.InvariantCulture);
            var destFileName = reader.GetString(DestinationFileNameOrdinal);
            Assert.Equal(csv.Length, srcSize);
            Assert.True(destSize < srcSize, $"Compressed size {destSize} should be smaller than original {srcSize}");
            Assert.Equal("gzip", reader.GetString(DestinationCompressionTypeOrdinal));

            CleanupStageFile(conn, stagePath, destFileName);
        }
        finally
        {
            stream.Dispose();
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    [SnowflakeFact]
    public async Task ShouldExposeQueryIdAfterSuccessfulUploadAsync()
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        var data = MakeCsvBytes();
        var stream = new MemoryStream(data);
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(StageType.NAMED, schemaName, tableName, stageName);
            var fileName = $"{Guid.NewGuid():N}.csv";

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"PUT file://{fileName} {stagePath} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
            using var reader = ExecutePutFromMemory(cmd, stream);
            Assert.True(reader.Read());

            var queryId = ReaderQueryId(reader, cmd);
            var destFileName = reader.GetString(DestinationFileNameOrdinal);
            Assert.NotNull(queryId);
            Guid.Parse(queryId);
            Assert.Equal(queryId, CommandQueryId(cmd));
            AssertQuerySuccess(cmd, queryId);

            CleanupStageFile(conn, stagePath, destFileName);
        }
        finally
        {
            stream.Dispose();
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    [SnowflakeFact]
    public void ShouldThrowWhenStreamIsNull()
    {
        using var conn = Fixture.Factory.Create(Output);
        conn.Open();
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "PUT file://null.csv @~ AUTO_COMPRESS=FALSE";
        Assert.Throws<ArgumentNullException>(() => ExecutePutFromMemory(cmd, null));
    }

    [SnowflakeFact]
    public void ShouldThrowWhenStreamIsDisposed()
    {
        var stream = new MemoryStream([1, 2, 3]);
        stream.Dispose();

        using var conn = Fixture.Factory.Create(Output);
        conn.Open();
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "PUT file://disposed.csv @~ AUTO_COMPRESS=FALSE";
        Assert.Throws<ObjectDisposedException>(() => ExecutePutFromMemory(cmd, stream));
    }

    [SnowflakeFact]
    public void ShouldThrowWhenStreamIsAtNonZeroPosition()
    {
        using var stream = new MemoryStream([1, 2, 3]);
        stream.Position = 2;

        using var conn = Fixture.Factory.Create(Output);
        conn.Open();
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "PUT file://offset.csv @~ AUTO_COMPRESS=FALSE";
        Assert.Throws<InvalidOperationException>(() => ExecutePutFromMemory(cmd, stream));
    }

    [SnowflakeFact]
    public void ShouldThrowWithoutQueryIdWhenConnectionIsClosed()
    {
        using var stream = new MemoryStream([1, 2, 3]);
        using var conn = Fixture.Factory.Create(Output);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "PUT file://closed.csv @~ AUTO_COMPRESS=FALSE";

        var ex = Assert.ThrowsAny<DbException>(() => ExecutePutFromMemory(cmd, stream));
        AssertClosedConnectionWithoutQueryId(ex);
    }

    [SnowflakeFact]
    public async Task ShouldThrowWithQueryIdWhenSqlSyntaxIsInvalidAsync()
    {
        using var stream = new MemoryStream([1, 2, 3]);
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "PUT SOME CODE FORCING SYNTAX ERROR";

        var ex = Assert.ThrowsAny<DbException>(() => ExecutePutFromMemory(cmd, stream));
        AssertSyntaxErrorWithQueryId(ex);
    }

    [SnowflakeFact]
    public async Task ShouldHandleStreamForNonPutCommandDifferentlyPerDriverAsync()
    {
        var newDriver = BehaviorDifference.NewDriverOnly("BD#put-from-memory-rejects-non-put-command");

        using var stream = new MemoryStream("this should be ignored"u8.ToArray());
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT 1 AS result";

        if (newDriver)
        {
            var ex = Assert.ThrowsAny<DbException>(() => ExecutePutFromMemory(cmd, stream));
            AssertNonPutCommandRejected(ex);
            Assert.Equal(0, stream.Position);
            return;
        }

        using var reader = ExecutePutFromMemory(cmd, stream);
        Assert.True(reader.Read());
        Assert.Equal("1", reader.GetString(0));
    }

    [SnowflakeTheory]
    [InlineData(20_000)]
    [InlineData(2 * UploadChunkSize + 1234)]
    public async Task ShouldReturnUploadedBytesUnchangedFromGetAsync(int payloadSize)
    {
        var payload = new byte[payloadSize];
        new Random(7).NextBytes(payload);
        const string fileName = "roundtrip.bin";
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        string destFileName;
        using (var put = conn.CreateCommand())
        {
            put.CommandText = $"PUT file://{fileName} @{stage} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
            using var reader = ExecutePutFromMemory(put, new MemoryStream(payload));
            Assert.True(reader.Read());
            Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
            destFileName = reader.GetString(DestinationFileNameOrdinal);
            Assert.EndsWith(fileName, destFileName, StringComparison.Ordinal);
        }

        using var downloadDirectory = new TemporaryDirectory();
        DownloadFromStage(conn, stage, destFileName, downloadDirectory);

        var downloaded = File.ReadAllBytes(Path.Combine(downloadDirectory.Path, destFileName));
        Assert.Equal(payload.Length, downloaded.Length);
        Assert.True(payload.AsSpan().SequenceEqual(downloaded), "The downloaded bytes differ from the uploaded bytes");
    }

    [SnowflakeFact]
    public async Task ShouldStoreGzipCompressedFileWhenAutoCompressIsTrueAsync()
    {
        var payload = MakeCsvBytes(500);
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        string destFileName;
        using (var put = conn.CreateCommand())
        {
            put.CommandText = $"PUT file://compressed.csv @{stage} AUTO_COMPRESS=TRUE OVERWRITE=TRUE";
            using var reader = ExecutePutFromMemory(put, new MemoryStream(payload));
            Assert.True(reader.Read());
            Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
            destFileName = reader.GetString(DestinationFileNameOrdinal);
        }

        Assert.EndsWith(".gz", destFileName, StringComparison.Ordinal);

        using var downloadDirectory = new TemporaryDirectory();
        DownloadFromStage(conn, stage, destFileName, downloadDirectory);

        using var compressed = File.OpenRead(Path.Combine(downloadDirectory.Path, destFileName));
        using var gzip = new GZipStream(compressed, CompressionMode.Decompress);
        using var decompressed = new MemoryStream();
        gzip.CopyTo(decompressed);
        Assert.Equal(payload, decompressed.ToArray());
    }

    [SnowflakeFact]
    public async Task ShouldTagStreamingPutWithTheCommandQueryTagWithoutChangingTheSessionTagAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = Fixture.Factory.Create(Output);
        conn.ConnectionString += ";query_tag=conn_tag_put";
        await conn.OpenAsync(ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        string queryId;
        using (var put = conn.CreateCommand())
        {
            put.CommandText = $"PUT file://tagged.csv @{stage} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
            SetQueryTag(put, "put_stmt_tag");
            using var reader = ExecutePutFromMemory(put, new MemoryStream(MakeCsvBytes()));
            Assert.True(reader.Read());
            Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
            queryId = ReaderQueryId(reader, put)!;
        }

        Assert.Equal("put_stmt_tag", QueryTagInHistory(conn, queryId));
        Assert.Equal("conn_tag_put", CurrentQueryTag(conn));
    }

    [SnowflakeFact]
    public async Task ShouldKeepTheConnectionQueryTagOnStreamingPutWithoutCommandQueryTagAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        using var conn = Fixture.Factory.Create(Output);
        conn.ConnectionString += ";query_tag=conn_tag_put";
        await conn.OpenAsync(ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        using var put = conn.CreateCommand();
        put.CommandText = $"PUT file://untagged.csv @{stage} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
        using var reader = ExecutePutFromMemory(put, new MemoryStream(MakeCsvBytes()));
        Assert.True(reader.Read());
        var queryId = ReaderQueryId(reader, put)!;

        Assert.Equal("conn_tag_put", QueryTagInHistory(conn, queryId));
    }

    [SnowflakeFact]
    public async Task ShouldHandleParameterBindingsWithStreamingPutDifferentlyPerDriverAsync()
    {
        var newDriver = BehaviorDifference.NewDriverOnly("BD#put-from-memory-rejects-parameter-bindings");

        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        using var put = conn.CreateCommand();
        put.CommandText = $"PUT file://bound.csv @{stage} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
        AddParameter(put, "1", DbType.Int64, "not a number");
        using var stream = new MemoryStream(MakeCsvBytes());

        var ex = Assert.ThrowsAny<DbException>(() => ExecutePutFromMemory(put, stream));
        if (newDriver)
        {
            var neu = Assert.IsType<NewSnowflakeNotSupportedException>(ex);
            Assert.Equal(ParameterBindingsNotSupportedErrorCode, neu.ErrorCode);
            Assert.Equal(0, stream.Position);
            return;
        }

        var old = Assert.IsType<OldSnowflakeDbException>(ex);
        Assert.Equal(InvalidBindValueErrorCode, old.ErrorCode);
        Assert.Equal(InvalidBindValueSqlState, old.SqlState);
        Assert.NotNull(old.QueryId);
        Assert.Contains("Invalid bind value (not a number) for type (FIXED)", old.Message, StringComparison.Ordinal);
    }

    [SnowflakeFact]
    public async Task ShouldSendMultiStatementCountWithStreamingPutAsync()
    {
        Skip.FutureMilestone("TODO(SNOW-4429197): multi-statement count is not sent by streaming PUT");
        using var conn = await OpenConnectionAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        using var put = conn.CreateCommand();
        put.CommandText = $"PUT file://count.csv @{stage} AUTO_COMPRESS=FALSE OVERWRITE=TRUE";
        AddParameter(put, "MULTI_STATEMENT_COUNT", DbType.Int16, (short)2);

        var ex = Assert.ThrowsAny<DbException>(() => ExecutePutFromMemory(put, new MemoryStream(MakeCsvBytes())));
        Assert.Contains("did not match the desired statement count 2", ex.Message, StringComparison.Ordinal);
    }

    private async Task PutFromMemoryAndVerifyRoundTripAsync(
        byte[] data,
        StageType stageType,
        bool autoCompress,
        bool expectCsvRoundTrip,
        int expectedFilesCount,
        CancellationToken cancellationToken)
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        var stream = new MemoryStream(data);
        using var conn = await OpenConnectionAsync(cancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(stageType, schemaName, tableName, stageName);
            var fileName = $"{Guid.NewGuid():N}.csv";
            var autoCompressFlag = autoCompress ? "TRUE" : "FALSE";

            using var cmd = conn.CreateCommand();
            cmd.CommandText = $"PUT file://{fileName} {stagePath} AUTO_COMPRESS={autoCompressFlag} OVERWRITE=TRUE";
            using var reader = ExecutePutFromMemory(cmd, stream);
            Assert.True(reader.Read());
            Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
            var errorDetails = reader.GetString(ErrorDetailsOrdinal) ?? "";
            Assert.Empty(errorDetails);

            var destFileName = reader.GetString(DestinationFileNameOrdinal);
            var queryId = ReaderQueryId(reader, cmd);
            Assert.NotNull(queryId);
            Guid.Parse(queryId);
            Assert.Equal(queryId, CommandQueryId(cmd));

            switch (autoCompress)
            {
                case true when data.Length > 0:
                    Assert.Equal("none", reader.GetString(SourceCompressionTypeOrdinal));
                    Assert.Equal("gzip", reader.GetString(DestinationCompressionTypeOrdinal));
                    break;
                case false:
                    Assert.Equal("none", reader.GetString(SourceCompressionTypeOrdinal));
                    Assert.Equal("none", reader.GetString(DestinationCompressionTypeOrdinal));
                    break;
            }

            VerifyFilesAreUploaded(conn, stagePath, expectedFilesCount);

            if (expectCsvRoundTrip && data.Length > 0)
            {
                var expectedRows = CountRows(data);
                CopyIntoAndVerify(conn, schemaName, tableName, stageType, stagePath, destFileName, expectedRows);
            }

            CleanupStageFile(conn, stagePath, destFileName);
        }
        finally
        {
            stream.Dispose();
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    private async Task PutFromMemoryAndVerifyUploadAsync(
        byte[] data,
        StageType stageType,
        bool autoCompress,
        string expectedSourceCompression,
        CancellationToken cancellationToken)
    {
        var tableName = UniqueName("PUT_MEM");
        var stageName = UniqueName("STAGE_MEM");
        var stream = new MemoryStream(data);
        using var conn = await OpenConnectionAsync(cancellationToken).ConfigureAwait(false);
        var schemaName = CurrentSchema(conn);
        try
        {
            CreateTableAndStage(conn, schemaName, tableName, stageName);
            var stagePath = StagePath(stageType, schemaName, tableName, stageName);
            var fileName = $"{Guid.NewGuid():N}.csv";
            var autoCompressFlag = autoCompress ? "TRUE" : "FALSE";

            string destFileName;
            using (var cmd = conn.CreateCommand())
            {
                cmd.CommandText = $"PUT file://{fileName} {stagePath} AUTO_COMPRESS={autoCompressFlag} OVERWRITE=TRUE";
                using var reader = ExecutePutFromMemory(cmd, stream);
                Assert.True(reader.Read());
                Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
                Assert.Empty(reader.GetString(ErrorDetailsOrdinal) ?? "");
                destFileName = reader.GetString(DestinationFileNameOrdinal);
                Assert.Equal(expectedSourceCompression, reader.GetString(SourceCompressionTypeOrdinal));
            }

            CleanupStageFile(conn, stagePath, destFileName);
        }
        finally
        {
            stream.Dispose();
            DropStageAndTable(conn, schemaName, stageName, tableName);
        }
    }

    private static void CopyIntoAndVerify(
        ISnowflakeDbConnection conn,
        string schemaName,
        string tableName,
        StageType stageType,
        string stagePath,
        string destFileName,
        int expectedRows)
    {
        using var command = conn.CreateCommand();
        command.CommandText = stageType == StageType.TABLE
            ? $"COPY INTO {schemaName}.{tableName}"
            : $"COPY INTO {schemaName}.{tableName} FROM {stagePath}/{destFileName}";
        command.ExecuteNonQuery();

        command.CommandText = $"SELECT COUNT(*) FROM {schemaName}.{tableName}";
        var count = (long)command.ExecuteScalar()!;
        Assert.Equal(expectedRows, count);

        command.CommandText = $"SELECT * FROM {schemaName}.{tableName} LIMIT 1";
        using var reader = command.ExecuteReader();
        Assert.True(reader.Read());
        for (var i = 0; i < s_colData.Length; i++)
            Assert.Equal(s_colData[i], reader.GetString(i));
    }

    private static void VerifyFilesAreUploaded(ISnowflakeDbConnection conn, string stage, int expectedFilesCount)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"LIST {stage}";
        using var reader = cmd.ExecuteReader();
        var rowCount = 0;
        while (reader.Read())
            rowCount++;
        Assert.Equal(expectedFilesCount, rowCount);
    }

    private static void CleanupStageFile(ISnowflakeDbConnection conn, string stagePath, string destFileName)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"REMOVE {stagePath}/{destFileName}";
        try
        {
            cmd.ExecuteNonQuery();
        }
        catch (Exception)
        {
        }
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(CancellationToken cancellationToken)
    {
        var conn = Fixture.Factory.Create(Output);
        await conn.OpenAsync(cancellationToken).ConfigureAwait(false);
        return conn;
    }

    private static string CreateTemporaryStage(ISnowflakeDbConnection conn)
    {
        var stageName = UniqueName("STAGE_MEM_GET");
        using var command = conn.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        command.ExecuteNonQuery();
        return stageName;
    }

    // GET runs through the synchronous API: the legacy driver rejects GET in async calls.
    private static void DownloadFromStage(ISnowflakeDbConnection conn, string stage, string fileName, TemporaryDirectory directory)
    {
        using var get = conn.CreateCommand();
        get.CommandText = $"GET @{stage}/{fileName} 'file://{directory.Path.Replace('\\', '/')}/'";
        using var reader = get.ExecuteReader();
        Assert.True(reader.Read(), "Expected a GET result row for the file");
    }

    private static string GzipSourceCompression(bool autoCompress) =>
        autoCompress || BehaviorDifference.NewDriverOnly("BD#put-from-memory-detects-gzip-source-without-auto-compress")
            ? "gzip"
            : "none";

    private static string UniqueName(string prefix) => $"{prefix}_{Guid.NewGuid():N}";

    private static string CurrentSchema(ISnowflakeDbConnection conn)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "select current_schema()";
        return Convert.ToString(cmd.ExecuteScalar(), CultureInfo.InvariantCulture)!;
    }

    private static void CreateTableAndStage(
        ISnowflakeDbConnection conn,
        string schemaName,
        string tableName,
        string stageName)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"CREATE OR REPLACE TABLE {schemaName}.{tableName} (C1 STRING, C2 STRING, C3 STRING)";
        command.ExecuteNonQuery();
        command.CommandText = $"CREATE OR REPLACE STAGE {schemaName}.{stageName}";
        command.ExecuteNonQuery();
    }

    private static void DropStageAndTable(
        ISnowflakeDbConnection conn,
        string schemaName,
        string stageName,
        string tableName)
    {
        using var command = conn.CreateCommand();
        try
        {
            command.CommandText = $"DROP STAGE IF EXISTS {schemaName}.{stageName}";
            command.ExecuteNonQuery();
        }
        catch (Exception)
        {
        }

        try
        {
            command.CommandText = $"DROP TABLE IF EXISTS {schemaName}.{tableName}";
            command.ExecuteNonQuery();
        }
        catch (Exception)
        {
        }
    }

    private static string StagePath(StageType stageType, string schemaName, string tableName, string stageName) =>
        stageType switch
        {
            StageType.TABLE => $"@{schemaName}.%{tableName}",
            StageType.NAMED => $"@{schemaName}.{stageName}",
            _ => throw new ArgumentOutOfRangeException(nameof(stageType))
        };

    private static byte[] MakeCsvBytes(int rows = 4)
    {
        var row = Encoding.UTF8.GetBytes($"{string.Join(",", s_colData)}\n");
        var csv = new byte[checked(row.Length * rows)];
        for (var i = 0; i < rows; i++)
            Buffer.BlockCopy(row, 0, csv, i * row.Length, row.Length);
        return csv;
    }

    private static int CountRows(byte[] csv)
    {
        var rows = 0;
        foreach (var b in csv)
        {
            if (b == (byte)'\n')
                rows++;
        }

        return rows;
    }

    private static byte[] MakeGzipBytes(byte[] raw)
    {
        using var output = new MemoryStream();
        using (var gzip = new GZipStream(output, CompressionMode.Compress, leaveOpen: true))
            gzip.Write(raw, 0, raw.Length);
        return output.ToArray();
    }

    private static DbDataReader ExecutePutFromMemory(IDbCommand cmd, MemoryStream? stream)
    {
        if (cmd is OldSnowflakeDbCommand oldCmd)
            return oldCmd.ExecuteDbDataReaderWithMemoryStream(stream!);
        return ((NewSnowflakeDbCommand)cmd).ExecuteDbDataReaderWithMemoryStream(stream!);
    }

    private static void AddParameter(IDbCommand command, string name, DbType dbType, object value)
    {
        var parameter = command.CreateParameter();
        parameter.ParameterName = name;
        parameter.DbType = dbType;
        parameter.Value = value;
        command.Parameters.Add(parameter);
    }

    private static void SetQueryTag(IDbCommand command, string queryTag)
    {
        switch (command)
        {
            case OldSnowflakeDbCommand oldCommand:
                oldCommand.QueryTag = queryTag;
                break;
            case NewSnowflakeDbCommand newCommand:
                newCommand.QueryTag = queryTag;
                break;
            default:
                throw new InvalidOperationException($"Unexpected command type {command.GetType()}");
        }
    }

    private static string CurrentQueryTag(ISnowflakeDbConnection conn)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SELECT CURRENT_QUERY_TAG()";
        return Convert.ToString(cmd.ExecuteScalar(), CultureInfo.InvariantCulture)!;
    }

    private static string QueryTagInHistory(ISnowflakeDbConnection conn, string queryId)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"SELECT QUERY_TAG FROM TABLE(INFORMATION_SCHEMA.QUERY_HISTORY_BY_SESSION(RESULT_LIMIT => 100)) WHERE QUERY_ID = '{queryId}'";
        return Convert.ToString(cmd.ExecuteScalar(), CultureInfo.InvariantCulture)!;
    }

    private static List<string> ListStageFileNames(ISnowflakeDbConnection conn, string stage)
    {
        using var cmd = conn.CreateCommand();
        cmd.CommandText = $"LIST @{stage}";
        using var reader = cmd.ExecuteReader();
        var names = new List<string>();
        while (reader.Read())
            names.Add(reader.GetString(0));
        return names;
    }

    private static string? CommandQueryId(IDbCommand command) =>
        command switch
        {
            OldSnowflakeDbCommand oldCmd => oldCmd.GetQueryId(),
            NewSnowflakeDbCommand newCmd => newCmd.GetQueryId(),
            _ => null
        };

    private static string? ReaderQueryId(IDataReader reader, IDbCommand command) =>
        reader is OldSnowflakeDbDataReader oldReader ? oldReader.GetQueryId() : CommandQueryId(command);

    private static void AssertQuerySuccess(IDbCommand cmd, string queryId)
    {
        if (cmd is OldSnowflakeDbCommand oldCmd)
        {
            Assert.Equal(OldQueryStatus.Success, oldCmd.GetQueryStatus(queryId));
            return;
        }

        Assert.Equal(NewQueryStatus.Success, ((NewSnowflakeDbCommand)cmd).GetQueryStatus(queryId));
    }

    private static void AssertClosedConnectionWithoutQueryId(Exception ex)
    {
        switch (ex)
        {
            case OldSnowflakeDbException old:
                Assert.Null(old.QueryId);
                Assert.Equal(ClosedConnectionErrorCode, old.ErrorCode);
                Assert.Null(old.SqlState);
                break;
            case NewSnowflakeDbException neu:
                Assert.Null(neu.QueryId);
                Assert.Equal(ClosedConnectionErrorCode, neu.ErrorCode);
                Assert.Null(neu.SqlState);
                break;
            default:
                Assert.Fail($"Unexpected exception type {ex.GetType()}: {ex.Message}");
                break;
        }
    }

    private static void AssertNonPutCommandRejected(Exception ex)
    {
        var neu = Assert.IsType<NewSnowflakeDbException>(ex);
        Assert.Equal(InternalErrorCode, neu.ErrorCode);
        Assert.Null(neu.SqlState);
        Assert.Contains("Upload stream requires a PUT SQL statement", neu.Message, StringComparison.Ordinal);
    }

    private static void AssertSyntaxErrorWithQueryId(Exception ex)
    {
        switch (ex)
        {
            case OldSnowflakeDbException old:
                Assert.NotNull(old.QueryId);
                Guid.Parse(old.QueryId);
                Assert.Equal(SyntaxErrorCode, old.ErrorCode);
                Assert.Equal(SyntaxErrorSqlState, old.SqlState);
                break;
            case NewSnowflakeDbException neu:
                Assert.NotNull(neu.QueryId);
                Guid.Parse(neu.QueryId);
                Assert.Equal(SyntaxErrorCode, neu.ErrorCode);
                Assert.Equal(SyntaxErrorSqlState, neu.SqlState);
                break;
            default:
                Assert.Fail($"Unexpected exception type {ex.GetType()}: {ex.Message}");
                break;
        }
    }
}
