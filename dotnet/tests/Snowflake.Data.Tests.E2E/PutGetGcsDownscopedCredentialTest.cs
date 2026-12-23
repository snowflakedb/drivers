extern alias OldDriver;
using System.Data.Common;
using System.Security.Cryptography;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;
using NewSnowflakeDbCommand = Snowflake.Data.Client.SnowflakeDbCommand;
using OldSnowflakeDbCommand = OldDriver::Snowflake.Data.Client.SnowflakeDbCommand;

namespace Snowflake.Data.Tests.E2E;

public sealed class PutGetGcsDownscopedCredentialTest : LiveE2ETestBase
{
    private const int DestinationFileNameOrdinal = 1;
    private const int ResultStatusOrdinal = 6;
    private const int LargeFileSizeBytes = 32 * 1024 * 1024;
    private const int MultiFileCount = 3;

    public PutGetGcsDownscopedCredentialTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    [SnowflakeTheory]
    [InlineData("true")]
    [InlineData("false")]
    public async Task ShouldApplyGcsDownscopedCredentialConnectionOptionAsync(string value)
    {
        if (value == "false")
            Skip.OnOldDriver("BD#gcs-use-downscoped-credential-from-connection-string", "the old driver ignores GCS_USE_DOWNSCOPED_CREDENTIAL in the connection string");
        var ct = TestContext.Current.CancellationToken;
        using var conn = await OpenConnectionAsync(value, ct).ConfigureAwait(false);

        using var cmd = conn.CreateCommand();
        cmd.CommandText = "SHOW PARAMETERS LIKE 'GCS_USE_DOWNSCOPED_CREDENTIAL'";
        using var reader = cmd.ExecuteReader();

        Assert.True(reader.Read(), "Expected one parameter row");
        Assert.Equal(value, reader.GetString(reader.GetOrdinal("value")));
        Assert.False(reader.Read(), "Expected exactly one parameter row");
    }

    [SnowflakeTheory]
    [InlineData("FALSE")]
    [InlineData("TRUE")]
    public async Task ShouldRoundTripSmallFileWithGcsDownscopedCredentialAsync(string overwrite)
    {
        Skip.For(SkipCondition.RunOnlyOnCloudGCP, "GCS downscoped credentials apply to GCP accounts only");
        var ct = TestContext.Current.CancellationToken;
        using var uploadDir = new TemporaryDirectory();
        using var downloadDir = new TemporaryDirectory();
        var fileName = $"small_{Guid.NewGuid():N}.bin";
        var content = RandomBytes(4 * 1024);
        File.WriteAllBytes(Path.Combine(uploadDir.Path, fileName), content);

        using var conn = await OpenConnectionAsync("true", ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        Assert.Equal(new[] { "UPLOADED" }, Put(conn, $"file://{ForUrl(uploadDir.Path)}/{fileName}", stage, overwrite));
        Assert.Equal(new[] { "DOWNLOADED" }, Get(conn, $"@{stage}/{fileName}", downloadDir.Path));

        Assert.Equal(Sha256(content), Sha256(File.ReadAllBytes(Path.Combine(downloadDir.Path, fileName))));
    }

    [SnowflakeTheory]
    [InlineData("FALSE")]
    [InlineData("TRUE")]
    public async Task ShouldRoundTripLargeFileWithGcsDownscopedCredentialAsync(string overwrite)
    {
        Skip.For(SkipCondition.RunOnlyOnCloudGCP, "GCS downscoped credentials apply to GCP accounts only");
        var ct = TestContext.Current.CancellationToken;
        using var uploadDir = new TemporaryDirectory();
        using var downloadDir = new TemporaryDirectory();
        var fileName = $"large_{Guid.NewGuid():N}.bin";
        var uploadPath = Path.Combine(uploadDir.Path, fileName);
        File.WriteAllBytes(uploadPath, RandomBytes(LargeFileSizeBytes));

        using var conn = await OpenConnectionAsync("true", ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        Assert.Equal(new[] { "UPLOADED" }, Put(conn, $"file://{ForUrl(uploadPath)}", stage, overwrite));
        Assert.Equal(new[] { "DOWNLOADED" }, Get(conn, $"@{stage}/{fileName}", downloadDir.Path));

        Assert.Equal(Sha256File(uploadPath), Sha256File(Path.Combine(downloadDir.Path, fileName)));
    }

    [SnowflakeFact]
    public async Task ShouldRoundTripMultipleFilesOverOneConnectionWithGcsDownscopedCredentialAsync()
    {
        Skip.For(SkipCondition.RunOnlyOnCloudGCP, "GCS downscoped credentials apply to GCP accounts only");
        var ct = TestContext.Current.CancellationToken;
        using var uploadDir = new TemporaryDirectory();
        using var downloadDir = new TemporaryDirectory();
        var prefix = $"multi_{Guid.NewGuid():N}";
        var contents = new Dictionary<string, byte[]>();
        for (var i = 0; i < MultiFileCount; i++)
        {
            var name = $"{prefix}_{i}.bin";
            contents[name] = RandomBytes(64 * 1024);
            File.WriteAllBytes(Path.Combine(uploadDir.Path, name), contents[name]);
        }

        using var conn = await OpenConnectionAsync("true", ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        var putStatuses = Put(conn, $"file://{ForUrl(uploadDir.Path)}/{prefix}_*.bin", stage, "FALSE");
        Assert.Equal(Enumerable.Repeat("UPLOADED", MultiFileCount), putStatuses);

        var getStatuses = Get(conn, $"@{stage}", downloadDir.Path);
        Assert.Equal(Enumerable.Repeat("DOWNLOADED", MultiFileCount), getStatuses);

        foreach (var entry in contents)
        {
            var actual = File.ReadAllBytes(Path.Combine(downloadDir.Path, entry.Key));
            Assert.Equal(Sha256(entry.Value), Sha256(actual));
        }
    }

    [SnowflakeTheory]
    [InlineData("FALSE")]
    [InlineData("TRUE")]
    public async Task ShouldRoundTripFileUploadedFromMemoryWithGcsDownscopedCredentialAsync(string overwrite)
    {
        Skip.For(SkipCondition.RunOnlyOnCloudGCP, "GCS downscoped credentials apply to GCP accounts only");
        var ct = TestContext.Current.CancellationToken;
        using var downloadDir = new TemporaryDirectory();
        var fileName = $"memory_{Guid.NewGuid():N}.bin";
        var content = RandomBytes(256 * 1024);

        using var conn = await OpenConnectionAsync("true", ct).ConfigureAwait(false);
        var stage = CreateTemporaryStage(conn);

        string uploadedName;
        using (var put = conn.CreateCommand())
        {
            put.CommandText = $"PUT file://{fileName} @{stage} AUTO_COMPRESS=FALSE OVERWRITE={overwrite}";
            using var stream = new MemoryStream(content);
            using var reader = ExecutePutFromMemory(put, stream);
            Assert.True(reader.Read());
            Assert.Equal("UPLOADED", reader.GetString(ResultStatusOrdinal));
            uploadedName = reader.GetString(DestinationFileNameOrdinal);
        }

        Assert.Equal(new[] { "DOWNLOADED" }, Get(conn, $"@{stage}/{uploadedName}", downloadDir.Path));

        Assert.Equal(Sha256(content), Sha256(File.ReadAllBytes(Path.Combine(downloadDir.Path, uploadedName))));
    }

    [SnowflakeFact]
    public async Task ShouldDownloadFileUploadedWithGcsDownscopedCredentialAfterDisablingItAsync()
    {
        Skip.For(SkipCondition.RunOnlyOnCloudGCP, "GCS downscoped credentials apply to GCP accounts only");
        var ct = TestContext.Current.CancellationToken;
        using var uploadDir = new TemporaryDirectory();
        using var downloadDir = new TemporaryDirectory();
        var fileName = $"presigned_get_{Guid.NewGuid():N}.bin";
        var content = RandomBytes(64 * 1024);
        File.WriteAllBytes(Path.Combine(uploadDir.Path, fileName), content);

        using var conn = await OpenConnectionAsync("true", ct).ConfigureAwait(false);
        conn.PreventPooling();
        var stage = CreateTemporaryStage(conn);
        Assert.Equal(new[] { "UPLOADED" }, Put(conn, $"file://{ForUrl(uploadDir.Path)}/{fileName}", stage, "FALSE"));

        SetSessionDownscopedCredential(conn, "false");
        Assert.Equal(new[] { "DOWNLOADED" }, Get(conn, $"@{stage}/{fileName}", downloadDir.Path));

        Assert.Equal(Sha256(content), Sha256(File.ReadAllBytes(Path.Combine(downloadDir.Path, fileName))));
    }

    private async Task<ISnowflakeDbConnection> OpenConnectionAsync(string downscoped, CancellationToken cancellationToken)
    {
        string baseConnectionString;
        using (var template = Fixture.Factory.Create(Output))
            baseConnectionString = template.ConnectionString;
        var separator = baseConnectionString.EndsWith(";", StringComparison.Ordinal) ? string.Empty : ";";
        var conn = Fixture.Factory.Create(Output, $"{baseConnectionString}{separator}GCS_USE_DOWNSCOPED_CREDENTIAL={downscoped};");
        await conn.OpenAsync(cancellationToken).ConfigureAwait(false);
        return conn;
    }

    private static void SetSessionDownscopedCredential(ISnowflakeDbConnection conn, string value)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"ALTER SESSION SET GCS_USE_DOWNSCOPED_CREDENTIAL = {value}";
        command.ExecuteNonQuery();
    }

    private static string CreateTemporaryStage(ISnowflakeDbConnection conn)
    {
        var stageName = $"GCS_DS_STAGE_{Guid.NewGuid():N}";
        using var command = conn.CreateCommand();
        command.CommandText = $"CREATE TEMPORARY STAGE {stageName}";
        command.ExecuteNonQuery();
        return stageName;
    }

    // PUT and GET run through the synchronous API: the legacy driver rejects them in async calls.
    private static string[] Put(ISnowflakeDbConnection conn, string source, string stage, string overwrite)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"PUT '{source}' @{stage} AUTO_COMPRESS=FALSE OVERWRITE={overwrite}";
        using var reader = command.ExecuteReader();
        return ReadStatuses(reader);
    }

    private static string[] Get(ISnowflakeDbConnection conn, string source, string directory)
    {
        using var command = conn.CreateCommand();
        command.CommandText = $"GET {source} 'file://{ForUrl(directory)}/'";
        using var reader = command.ExecuteReader();
        return ReadStatuses(reader);
    }

    private static string[] ReadStatuses(DbDataReader reader)
    {
        var statuses = new List<string>();
        while (reader.Read())
            statuses.Add(reader.GetString(ResultStatusOrdinal));
        return statuses.ToArray();
    }

    private static DbDataReader ExecutePutFromMemory(IDbCommand cmd, MemoryStream stream)
    {
        if (cmd is OldSnowflakeDbCommand oldCmd)
            return oldCmd.ExecuteDbDataReaderWithMemoryStream(stream);
        return ((NewSnowflakeDbCommand)cmd).ExecuteDbDataReaderWithMemoryStream(stream);
    }

    private static string ForUrl(string path) => path.Replace('\\', '/');

    private static byte[] RandomBytes(int length)
    {
        var bytes = new byte[length];
        using var generator = RandomNumberGenerator.Create();
        generator.GetBytes(bytes);
        return bytes;
    }

    private static string Sha256(byte[] bytes)
    {
        using var sha256 = SHA256.Create();
        return BitConverter.ToString(sha256.ComputeHash(bytes));
    }

    private static string Sha256File(string path)
    {
        using var stream = File.OpenRead(path);
        using var sha256 = SHA256.Create();
        return BitConverter.ToString(sha256.ComputeHash(stream));
    }
}
