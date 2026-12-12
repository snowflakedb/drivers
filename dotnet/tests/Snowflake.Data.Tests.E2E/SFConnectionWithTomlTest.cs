extern alias OldDriver;
using System.Data.Common;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using Snowflake.Data.Configuration;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

[Collection(ProcessEnvironmentCollection.Name)]
[Trait("Category", "Dsn")]
public sealed class SFConnectionWithTomlTest : LiveE2ETestBase, IDisposable
{
    private const string UserHome = "HOME";
    private const string XdgConfigHome = "XDG_CONFIG_HOME";
    private const string OtherSchema = "INFORMATION_SCHEMA";
    private const int InternalErrorCode = 270001;
    private const int MissingRequiredPropertyErrorCode = 270006;
    private const string ConnectionFailureSqlState = "08006";

    private readonly string _workingDirectory =
        Path.Combine(Path.GetTempPath(), $"toml_config_folder_{Guid.NewGuid():N}");

    private readonly string _baseConnectionString;

    public SFConnectionWithTomlTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
        Directory.CreateDirectory(_workingDirectory);
        RestrictToOwner("700", _workingDirectory);
        _baseConnectionString = BaseConnectionString();
        WriteToml(("default", _baseConnectionString, null));
    }

    public void Dispose()
    {
        Directory.Delete(_workingDirectory, true);
    }

    [SnowflakeFact]
    public async Task ShouldOpenDefaultConnectionReadFromLocalTomlAsync()
    {
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        using var conn = Fixture.Factory.Create(Output, string.Empty);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Open, conn.State);
    }

    [SnowflakeFact]
    public async Task ShouldApplySessionSettingsOfDefaultTomlProfileAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var expected = await SessionContextAsync(_baseConnectionString, ct).ConfigureAwait(false);
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        var actual = await SessionContextAsync(string.Empty, ct).ConfigureAwait(false);

        Assert.Equal(expected, actual);
    }

    [SnowflakeFact]
    public async Task ShouldOpenProfileNamedByDefaultConnectionNameAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        Assert.NotEqual(OtherSchema, (await SessionContextAsync(_baseConnectionString, ct).ConfigureAwait(false)).Schema);
        WriteToml(
            ("default", _baseConnectionString, null),
            ("other", _baseConnectionString, ("schema", OtherSchema)));
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, "other");

        var context = await SessionContextAsync(string.Empty, ct).ConfigureAwait(false);

        Assert.Equal(OtherSchema, context.Schema);
    }

    [SnowflakeFact]
    public async Task ShouldIgnoreTomlWhenConnectionStringIsNotEmptyAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var expected = await SessionContextAsync(_baseConnectionString, ct).ConfigureAwait(false);
        WriteToml(("default", _baseConnectionString, ("schema", OtherSchema)));
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        var actual = await SessionContextAsync(_baseConnectionString, ct).ConfigureAwait(false);

        Assert.NotEqual(OtherSchema, actual.Schema);
        Assert.Equal(expected, actual);
    }

    [SnowflakeFact]
    public async Task ShouldNotMergeTomlKeysMissingFromConnectionStringAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        var withoutSchema = new DbConnectionStringBuilder { ConnectionString = _baseConnectionString };
        Assert.True(withoutSchema.Remove("schema"));
        var expected = await SessionContextAsync(withoutSchema.ConnectionString, ct).ConfigureAwait(false);
        WriteToml(("default", _baseConnectionString, ("schema", OtherSchema)));
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        var actual = await SessionContextAsync(withoutSchema.ConnectionString, ct).ConfigureAwait(false);

        Assert.Equal(expected, actual);
    }

    [SnowflakeFact]
    public async Task ShouldThrowWhenDefaultConnectionNameNotFoundInTomlAsync()
    {
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, "notfoundconnection");

        using var conn = Fixture.Factory.Create(Output, string.Empty);
        var thrown = await Assert.ThrowsAnyAsync<DbException>(
            () => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        if (BehaviorDifference.NewDriverOnly("BD#toml-connection-not-found-error-code"))
            AssertIsSnowflakeDbException(thrown, MissingRequiredPropertyErrorCode, null);
        else
            AssertIsSnowflakeDbException(thrown, InternalErrorCode, ConnectionFailureSqlState);
    }

    [SnowflakeFact]
    public async Task ShouldThrowWhenTomlFileNotFoundAsync()
    {
        using var userHome = ProcessEnvironmentVariable.Set(UserHome, _workingDirectory);
        using var xdgConfigHome = ProcessEnvironmentVariable.Set(XdgConfigHome, null);
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, Path.Combine(_workingDirectory, "InvalidFolder"));
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        using var conn = Fixture.Factory.Create(Output, string.Empty);
        var thrown = await Assert.ThrowsAnyAsync<DbException>(
            () => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        AssertIsSnowflakeDbException(thrown, MissingRequiredPropertyErrorCode, null);
    }

    [SnowflakeFact]
    public async Task ShouldOpenWorldReadableTomlWhenPermissionWarningIsSkippedAsync()
    {
        SkipUnlessPermissionsApply();
        RestrictToOwner("644", TomlPath());
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);
        using var skipWarning = ProcessEnvironmentVariable.Set(EnvVars.SkipWarnForFilePermissionsVerification.Name, string.Empty);

        using var conn = Fixture.Factory.Create(Output, string.Empty);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Open, conn.State);
    }

    [SnowflakeFact]
    public async Task ShouldRejectWorldWritableTomlEvenWhenPermissionWarningIsSkippedAsync()
    {
        SkipUnlessPermissionsApply();
        RestrictToOwner("666", TomlPath());
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, _workingDirectory);
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);
        using var skipWarning = ProcessEnvironmentVariable.Set(EnvVars.SkipWarnForFilePermissionsVerification.Name, "true");

        using var conn = Fixture.Factory.Create(Output, string.Empty);

        var thrown = await Assert.ThrowsAnyAsync<DbException>(
            () => conn.OpenAsync(TestContext.Current.CancellationToken)).ConfigureAwait(false);

        AssertIsSnowflakeDbException(thrown, InternalErrorCode, ConnectionFailureSqlState);
        Assert.Contains($"Insecure file permissions on {TomlPath()}: File is writable by group or others", thrown.Message);
    }

    [SnowflakeFact]
    public async Task ShouldReadPlatformConfigDirectoryWhenSnowflakeHomeFolderIsMissingAsync()
    {
        Skip.OnOldDriver("BD#snowflake-home-missing-folder-falls-back-to-platform-config-dir", "the old driver reads connections.toml only from SNOWFLAKE_HOME");
        Skip.When(RuntimeInformation.IsOSPlatform(OSPlatform.Windows), "the Windows platform config directory cannot be redirected through the environment");
        var platformConfigDirectory = PlatformConfigDirectory();
        Directory.CreateDirectory(platformConfigDirectory);
        File.Move(TomlPath(), Path.Combine(platformConfigDirectory, "connections.toml"));
        using var userHome = ProcessEnvironmentVariable.Set(UserHome, _workingDirectory);
        using var xdgConfigHome = ProcessEnvironmentVariable.Set(XdgConfigHome, null);
        using var home = ProcessEnvironmentVariable.Set(EnvVars.SnowflakeHome.Name, Path.Combine(_workingDirectory, "InvalidFolder"));
        using var defaultName = ProcessEnvironmentVariable.Set(EnvVars.DefaultConnectionName.Name, null);

        using var conn = Fixture.Factory.Create(Output, string.Empty);
        await conn.OpenAsync(TestContext.Current.CancellationToken).ConfigureAwait(false);

        Assert.Equal(ConnectionState.Open, conn.State);
    }

    private static void AssertIsSnowflakeDbException(Exception exception, int expectedErrorCode, string? expectedSqlState)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var old = Assert.IsType<OldSnowflakeDbException>(exception);
            Assert.Equal(expectedErrorCode, old.ErrorCode);
            Assert.Equal(expectedSqlState, old.SqlState);
        }
        else
        {
            var current = Assert.IsAssignableFrom<NewSnowflakeDbException>(exception);
            Assert.Equal(expectedErrorCode, current.ErrorCode);
            Assert.Equal(expectedSqlState, current.SqlState);
        }
    }

    private static async Task<string> ScalarAsync(ISnowflakeDbConnection connection, string sql, CancellationToken ct)
    {
        using var cmd = connection.CreateCommand();
        cmd.CommandText = sql;
        return Convert.ToString(await cmd.ExecuteScalarAsync(ct).ConfigureAwait(false), CultureInfo.InvariantCulture) ?? string.Empty;
    }

    private async Task<SessionContext> SessionContextAsync(string connectionString, CancellationToken ct)
    {
        using var conn = Fixture.Factory.Create(Output, connectionString);
        await conn.OpenAsync(ct).ConfigureAwait(false);
        return new SessionContext(
            await ScalarAsync(conn, "SELECT CURRENT_WAREHOUSE()", ct).ConfigureAwait(false),
            await ScalarAsync(conn, "SELECT CURRENT_DATABASE()", ct).ConfigureAwait(false),
            await ScalarAsync(conn, "SELECT CURRENT_SCHEMA()", ct).ConfigureAwait(false),
            await ScalarAsync(conn, "SELECT CURRENT_ROLE()", ct).ConfigureAwait(false));
    }

    private string TomlPath() => Path.Combine(_workingDirectory, "connections.toml");

    // The sf_core fallback directory under a user home of _workingDirectory, with XDG_CONFIG_HOME unset.
    private string PlatformConfigDirectory() =>
        RuntimeInformation.IsOSPlatform(OSPlatform.OSX)
            ? Path.Combine(_workingDirectory, "Library", "Application Support", "snowflake")
            : Path.Combine(_workingDirectory, ".config", "snowflake");

    private static void SkipUnlessPermissionsApply()
    {
        Skip.When(TestDriver.Current == TestDriver.Kind.Old, "sf_core checks configuration file permissions only in the new driver");
        Skip.When(RuntimeInformation.IsOSPlatform(OSPlatform.Windows), "file permission modes do not apply on Windows");
    }

    private string BaseConnectionString()
    {
        using var connection = Fixture.Factory.Create(Output);
        return connection.ConnectionString;
    }

    private void WriteToml(params (string Name, string ConnectionString, (string Key, string Value)? Override)[] profiles)
    {
        var toml = new StringBuilder();
        foreach (var (name, connectionString, overrideValue) in profiles)
        {
            toml.Append('[').Append(name).Append("]\n");
            foreach (var property in connectionString.Split([';'], StringSplitOptions.RemoveEmptyEntries))
            {
                var separator = property.IndexOf('=');
                var key = property.Substring(0, separator);
                var tomlKey = string.Equals(key, "db", StringComparison.OrdinalIgnoreCase) ? "database" : key;
                var value = overrideValue is { } o && string.Equals(o.Key, key, StringComparison.OrdinalIgnoreCase)
                    ? o.Value
                    : property.Substring(separator + 1);
                toml.Append(tomlKey).Append(" = \"").Append(value.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"\n");
            }
        }

        File.WriteAllText(TomlPath(), toml.ToString());
        RestrictToOwner("600", TomlPath());
    }

    // The profiles hold live test credentials.
    private static void RestrictToOwner(string mode, string path)
    {
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
            return;

        using var chmod = Process.Start("chmod", $"{mode} \"{path}\"");
        chmod.WaitForExit();
        Assert.Equal(0, chmod.ExitCode);
    }

    private sealed record SessionContext(string Warehouse, string Database, string Schema, string Role);
}
