using System.Runtime.InteropServices;
using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core.CredentialManager;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.Core.CredentialManager;

[Collection(SnowflakeCredentialManagerFactoryCollection.Name)]
[Trait("Category", "Unit")]
[Trait("Category", "Interop")]
public sealed class SnowflakeCredentialManagerFactoryTest : IDisposable
{
    private readonly ISnowflakeCredentialManager _previousManager;
    private readonly string _credentialCacheDirectory;
    private readonly ProcessEnvironmentVariable _credentialCacheDirectoryVariable;

    public SnowflakeCredentialManagerFactoryTest()
    {
        _previousManager = SnowflakeCredentialManagerFactory.GetCredentialManager();
        _credentialCacheDirectory = Directory.CreateDirectory(
            Path.Combine(Path.GetTempPath(), "snowflake-credential-cache-" + Guid.NewGuid().ToString("N"))).FullName;
        _credentialCacheDirectoryVariable = ProcessEnvironmentVariable.Set(
            "SF_TEMPORARY_CREDENTIAL_CACHE_DIR",
            _credentialCacheDirectory);
    }

    public void Dispose()
    {
        try
        {
            SnowflakeCredentialManagerFactory.SetCredentialManager(_previousManager);
        }
        finally
        {
            _credentialCacheDirectoryVariable.Dispose();
            try
            {
                Directory.Delete(_credentialCacheDirectory, recursive: true);
            }
            catch (IOException)
            {
            }
            catch (UnauthorizedAccessException)
            {
            }
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UseDefaultReturnsTheDefaultStore()
    {
        SnowflakeCredentialManagerFactory.UseDefaultCredentialManager();

        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, SnowflakeCredentialManagerFactory.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UseInMemoryReturnsTheSharedInstance()
    {
        SnowflakeCredentialManagerFactory.UseInMemoryCredentialManager();
        var manager = SnowflakeCredentialManagerFactory.GetCredentialManager();

        Assert.Same(SFCredentialManagerInMemoryImpl.Instance, manager);
        try
        {
            manager.SaveCredentials("factory-memory-key", "factory-memory-token");
            Assert.Equal("factory-memory-token", manager.GetCredentials("factory-memory-key"));
            manager.RemoveCredentials("factory-memory-key");
            Assert.Equal(string.Empty, manager.GetCredentials("factory-memory-key"));
        }
        finally
        {
            manager.RemoveCredentials("factory-memory-key");
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CustomManagerIsTheInstanceGetReturns()
    {
        var custom = new SFCredentialManagerInMemoryImpl(NullLogger.Instance);

        SnowflakeCredentialManagerFactory.SetCredentialManager(custom);

        Assert.Same(custom, SnowflakeCredentialManagerFactory.GetCredentialManager());
        custom.SaveCredentials("factory-custom-key", "factory-custom-token");
        Assert.Equal("factory-custom-token", SnowflakeCredentialManagerFactory.GetCredentialManager().GetCredentials("factory-custom-key"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultAndFileStoresRejectDirectCalls()
    {
        SnowflakeCredentialManagerFactory.UseDefaultCredentialManager();
        AssertDirectCallsThrow(SnowflakeCredentialManagerFactory.GetCredentialManager());

        if (!RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
        {
            SnowflakeCredentialManagerFactory.UseFileCredentialManager();
            AssertDirectCallsThrow(SnowflakeCredentialManagerFactory.GetCredentialManager());
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FileAndWindowsStoresFollowTheOperatingSystem()
    {
        SnowflakeCredentialManagerFactory.UseDefaultCredentialManager();

        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
        {
            var exception = Assert.Throws<PlatformNotSupportedException>(SnowflakeCredentialManagerFactory.UseFileCredentialManager);
            Assert.Equal("File credential manager implementation is not supported on Windows", exception.Message);
            Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, SnowflakeCredentialManagerFactory.GetCredentialManager());

            SnowflakeCredentialManagerFactory.UseWindowsCredentialManager();
            Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, SnowflakeCredentialManagerFactory.GetCredentialManager());
            return;
        }

        var windows = Assert.Throws<PlatformNotSupportedException>(SnowflakeCredentialManagerFactory.UseWindowsCredentialManager);
        Assert.Equal("Windows native credential manager implementation can be used only on Windows", windows.Message);
        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, SnowflakeCredentialManagerFactory.GetCredentialManager());

        SnowflakeCredentialManagerFactory.UseFileCredentialManager();
        Assert.Same(SfCoreManagedCredentialManager.FileInstance, SnowflakeCredentialManagerFactory.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullManagerIsReportedThroughThePublicException()
    {
        var exception = Assert.Throws<SnowflakeDbException>(() => SnowflakeCredentialManagerFactory.SetCredentialManager(null!));

        Assert.Equal(270001, exception.ErrorCode);
        Assert.Equal(
            "Error: Snowflake Internal Error: Credential manager cannot be null. If you want to use the default credential manager, please call the UseDefaultCredentialManager method. SqlState: , VendorCode: 270001, QueryId: ",
            exception.Message);
        Assert.Same(_previousManager, SnowflakeCredentialManagerFactory.GetCredentialManager());
    }

    private static void AssertDirectCallsThrow(ISnowflakeCredentialManager manager)
    {
        var get = Assert.Throws<NotSupportedException>(() => manager.GetCredentials("key"));
        Assert.Contains("UseInMemoryCredentialManager", get.Message, StringComparison.Ordinal);
        Assert.Contains("SetCredentialManager", get.Message, StringComparison.Ordinal);
        Assert.Throws<NotSupportedException>(() => manager.SaveCredentials("key", "token"));
        Assert.Throws<NotSupportedException>(() => manager.RemoveCredentials("key"));
    }
}
