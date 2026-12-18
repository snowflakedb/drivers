using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Interop;
using Snowflake.Data.Interop.Callback;

namespace Snowflake.Data.Tests.Interop;

/// <summary>
/// Token-cache callbacks against the sf_core stub: round trips, foreign threads, failures, and handle lifetime.
/// </summary>
[Collection("Interop")]
[Trait("Category", "Interop")]
public sealed class TokenCacheInteropTest : IDisposable
{
    private const int LargeTokenChars = 64 * 1024;

    private readonly SfCoreTokenCacheBridge _bridge = new(SfCoreInteropProvider.SfCore);

    public TokenCacheInteropTest() => ResetToDefault();

    public void Dispose() => ResetToDefault();

    [SnowflakeFact]
    public void CustomManager_RoundTripsTokenThenReportsNotFound() =>
        AssertRoundTrip("session-key", "token-value");

    [SnowflakeFact]
    public void ForeignThread_SaveGetRemove_RoundTripsOnANativeThread()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new MapCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var save = TokenCacheStub.Foreign(TokenCacheStub.SaveOperation, "foreign-key", "foreign-token");
        Assert.Equal(TokenCacheStatus.Ok, save.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, save.Callback);

        var get = TokenCacheStub.Foreign(TokenCacheStub.GetOperation, "foreign-key", null);
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, get.Callback);
        Assert.Equal("foreign-token", get.Token);

        var remove = TokenCacheStub.Foreign(TokenCacheStub.RemoveOperation, "foreign-key", null);
        Assert.Equal(TokenCacheStatus.Ok, remove.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, remove.Callback);

        var missing = TokenCacheStub.Foreign(TokenCacheStub.GetOperation, "foreign-key", null);
        Assert.Equal(TokenCacheStatus.Ok, missing.Dispatch);
        Assert.Equal(TokenCacheStatus.NotFound, missing.Callback);
        Assert.Null(missing.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact]
    public void ThrowingManager_ForeignThreadReceivesErrorAndLaterCallsSucceed()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new ThrowingCredentialManager()));

        var save = TokenCacheStub.Foreign(TokenCacheStub.SaveOperation, "throw-key", "throw-token");
        Assert.Equal(TokenCacheStatus.Ok, save.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, save.Callback);

        var get = TokenCacheStub.Foreign(TokenCacheStub.GetOperation, "throw-key", null);
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, get.Callback);

        var remove = TokenCacheStub.Foreign(TokenCacheStub.RemoveOperation, "throw-key", null);
        Assert.Equal(TokenCacheStatus.Ok, remove.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, remove.Callback);

        AssertRoundTrip("after-throw", "still-alive");
    }

    [SnowflakeFact]
    public void NullOrEmptyCredential_GetReportsNotFoundWithoutABuffer()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new NullOrEmptyCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var missing = TokenCacheStub.Get("null-key");
        Assert.Equal(TokenCacheStatus.Ok, missing.Dispatch);
        Assert.Equal(TokenCacheStatus.NotFound, missing.Callback);
        Assert.Null(missing.Token);

        var empty = TokenCacheStub.Get("empty-key");
        Assert.Equal(TokenCacheStatus.Ok, empty.Dispatch);
        Assert.Equal(TokenCacheStatus.NotFound, empty.Callback);
        Assert.Null(empty.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact]
    public void UnicodeKeyAndToken_RoundTripVerbatim()
    {
        const string key = "këy-中文-🔑";
        const string token = "tökën-日本語-😀";
        Assert.NotEqual(key.Length, Encoding.UTF8.GetByteCount(key));
        Assert.NotEqual(token.Length, Encoding.UTF8.GetByteCount(token));
        AssertRoundTrip(key, token);
    }

    [SnowflakeFact]
    public void InvalidUtf8Key_GetReportsErrorWithoutABuffer()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new MapCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var get = TokenCacheStub.GetRaw([0xE4, 0xB8]);
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, get.Callback);
        Assert.Null(get.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact]
    public void LoneSurrogateToken_GetReportsErrorWithoutABuffer()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new LoneSurrogateCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var get = TokenCacheStub.Get("surrogate-key");
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, get.Callback);
        Assert.Null(get.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact]
    public void LargeToken_RoundTrips64KiB() =>
        AssertRoundTrip("large-key", new string('x', LargeTokenChars));

    [SnowflakeFact]
    public void ConcurrentNativeThreads_SaveGetAndRemoveSucceed()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new MapCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();
        const uint threads = 8;

        var saves = TokenCacheStub.Concurrent(threads, TokenCacheStub.SaveOperation, "concurrent-key", "concurrent-token");
        Assert.Equal(TokenCacheStatus.Ok, saves.Dispatch);
        Assert.Equal(threads, saves.OkCount);
        Assert.Equal(0u, saves.ErrorCount);

        var gets = TokenCacheStub.Concurrent(threads, TokenCacheStub.GetOperation, "concurrent-key", null);
        Assert.Equal(TokenCacheStatus.Ok, gets.Dispatch);
        Assert.Equal(threads, gets.OkCount);
        Assert.Equal(0u, gets.ErrorCount);
        Assert.Equal("concurrent-token", TokenCacheStub.Get("concurrent-key").Token);

        var removes = TokenCacheStub.Concurrent(threads, TokenCacheStub.RemoveOperation, "concurrent-key", null);
        Assert.Equal(TokenCacheStatus.Ok, removes.Dispatch);
        Assert.Equal(threads, removes.OkCount);
        Assert.Equal(0u, removes.ErrorCount);

        var missing = TokenCacheStub.Get("concurrent-key");
        Assert.Equal(TokenCacheStatus.NotFound, missing.Callback);
        Assert.Null(missing.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void Release_CollectsReplacedManager_AndRejectedConfigureKeepsIt()
    {
        var first = Install("first-token");
        Assert.Equal("first-token", TokenCacheStub.Get("lifetime").Token);
        Assert.True(first.IsAlive);

        Assert.Equal(TokenCacheStatus.InvalidArg, TokenCacheStub.ConfigureKind((TokenCacheKind)99));
        Assert.Equal(TokenCacheStatus.InvalidArg, TokenCacheStub.ConfigureNullCallbacks());
        Assert.Equal(TokenCacheStatus.InvalidArg, TokenCacheStub.ConfigureZeroed());
        Assert.Equal("first-token", TokenCacheStub.Get("lifetime").Token);
        Assert.True(first.IsAlive);

        var second = Install("second-token");
        Collect();
        Assert.False(first.IsAlive);
        Assert.True(second.IsAlive);
        Assert.Equal("second-token", TokenCacheStub.Get("lifetime").Token);

        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureDefault());
        Collect();
        Assert.False(second.IsAlive);
        Assert.Equal(TokenCacheStatus.InvalidArg, TokenCacheStub.Get("lifetime").Dispatch);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConfigureCustom_ConfigureThrows_FreesTheHandle()
    {
        var bridge = new SfCoreTokenCacheBridge(new ThrowingConfigureInterop());
        var weak = InstallThrown(bridge);
        Collect();
        Assert.False(weak.IsAlive);
    }

    [SnowflakeFact]
    public void OversizedToken_GetReportsErrorWithoutABuffer()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new OversizedCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var get = TokenCacheStub.Get("oversize-key");
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Error, get.Callback);
        Assert.Null(get.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConfigureCustom_NativeRejection_FreesTheHandle()
    {
        var rejecting = new RejectingTokenCacheInterop();
        var bridge = new SfCoreTokenCacheBridge(rejecting);
        var weak = InstallRejected(bridge, out var status);

        Assert.Equal(TokenCacheStatus.InvalidArg, status);
        Assert.Equal(TokenCacheKind.Custom, rejecting.Kind);
        Assert.NotEqual(default(nint), rejecting.UserData);
        Collect();
        Assert.False(weak.IsAlive);
    }

    [SnowflakeFact]
    public void ConfigureFile_FollowsPlatformSupport()
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new MapCredentialManager()));
        var save = TokenCacheStub.Save("file-key", "kept");
        Assert.Equal(TokenCacheStatus.Ok, save.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, save.Callback);

        var status = _bridge.ConfigureFile();
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
        {
            Assert.Equal(TokenCacheStatus.InvalidArg, status);
            Assert.Equal("kept", TokenCacheStub.Get("file-key").Token);
            return;
        }

        Assert.Equal(TokenCacheStatus.Ok, status);
        Assert.Equal(TokenCacheStatus.InvalidArg, TokenCacheStub.Get("file-key").Dispatch);
    }

    [SnowflakeFact]
    public void ConfigureCustom_NullManager_Throws()
    {
        var exception = Assert.Throws<ArgumentNullException>(() => _bridge.ConfigureCustom(null!));
        Assert.Equal("manager", exception.ParamName);
    }

    [SnowflakeFact]
    public void Constructor_NullInterop_Throws()
    {
        var exception = Assert.Throws<ArgumentNullException>(() => new SfCoreTokenCacheBridge(null!));
        Assert.Equal("interop", exception.ParamName);
    }

    private void AssertRoundTrip(string key, string token)
    {
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(new MapCredentialManager()));
        var leaksBefore = TokenCacheStub.LeakedBuffers();

        var save = TokenCacheStub.Save(key, token);
        Assert.Equal(TokenCacheStatus.Ok, save.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, save.Callback);

        var get = TokenCacheStub.Get(key);
        Assert.Equal(TokenCacheStatus.Ok, get.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, get.Callback);
        Assert.Equal(token, get.Token);

        var remove = TokenCacheStub.Remove(key);
        Assert.Equal(TokenCacheStatus.Ok, remove.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, remove.Callback);

        var missing = TokenCacheStub.Get(key);
        Assert.Equal(TokenCacheStatus.Ok, missing.Dispatch);
        Assert.Equal(TokenCacheStatus.NotFound, missing.Callback);
        Assert.Null(missing.Token);
        Assert.Equal(leaksBefore, TokenCacheStub.LeakedBuffers());
    }

    private void ResetToDefault()
    {
        var status = _bridge.ConfigureDefault();
        if (status != TokenCacheStatus.Ok)
            throw new InvalidOperationException($"Resetting the token cache to the default kind failed with status {status}.");
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private WeakReference Install(string token)
    {
        var manager = new MapCredentialManager();
        var weak = new WeakReference(manager);
        Assert.Equal(TokenCacheStatus.Ok, _bridge.ConfigureCustom(manager));
        var save = TokenCacheStub.Save("lifetime", token);
        Assert.Equal(TokenCacheStatus.Ok, save.Dispatch);
        Assert.Equal(TokenCacheStatus.Ok, save.Callback);
        return weak;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference InstallThrown(SfCoreTokenCacheBridge bridge)
    {
        var manager = new MapCredentialManager();
        var weak = new WeakReference(manager);
        Assert.Throws<InvalidOperationException>(() => bridge.ConfigureCustom(manager));
        return weak;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference InstallRejected(SfCoreTokenCacheBridge bridge, out TokenCacheStatus status)
    {
        var manager = new MapCredentialManager();
        var weak = new WeakReference(manager);
        status = bridge.ConfigureCustom(manager);
        return weak;
    }

    private static void Collect()
    {
        GC.Collect(2, GCCollectionMode.Forced, blocking: true, compacting: true);
        GC.WaitForPendingFinalizers();
        GC.Collect(2, GCCollectionMode.Forced, blocking: true, compacting: true);
    }

    private sealed class MapCredentialManager : ISnowflakeCredentialManager
    {
        private readonly ConcurrentDictionary<string, string> _values = new();

        public string GetCredentials(string key) => _values.TryGetValue(key, out var value) ? value : null!;

        public void RemoveCredentials(string key) => _values.TryRemove(key, out _);

        public void SaveCredentials(string key, string token) => _values[key] = token;
    }

    private sealed class ThrowingCredentialManager : ISnowflakeCredentialManager
    {
        public string GetCredentials(string key) => throw new InvalidOperationException("GetCredentials failed.");

        public void RemoveCredentials(string key) => throw new InvalidOperationException("RemoveCredentials failed.");

        public void SaveCredentials(string key, string token) => throw new InvalidOperationException("SaveCredentials failed.");
    }

    private sealed class OversizedCredentialManager : ISnowflakeCredentialManager
    {
        public string GetCredentials(string key) => new string('x', TokenCacheCallbackProvider.MaxTokenBytes + 1);

        public void RemoveCredentials(string key)
        {
        }

        public void SaveCredentials(string key, string token)
        {
        }
    }

    private sealed class LoneSurrogateCredentialManager : ISnowflakeCredentialManager
    {
        public string GetCredentials(string key) => "\uD800";

        public void RemoveCredentials(string key)
        {
        }

        public void SaveCredentials(string key, string token)
        {
        }
    }

    private sealed class NullOrEmptyCredentialManager : ISnowflakeCredentialManager
    {
        public string GetCredentials(string key) => key == "null-key" ? null! : string.Empty;

        public void RemoveCredentials(string key)
        {
        }

        public void SaveCredentials(string key, string token)
        {
        }
    }
}
