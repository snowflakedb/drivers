using System.Collections.Concurrent;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.CredentialManager;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interop;

namespace Snowflake.Data.Tests.Core.CredentialManager;

[Trait("Category", "Unit")]
public sealed class CredentialManagerRegistryTest
{
    private const string NullManagerMessage =
        "Credential manager cannot be null. If you want to use the default credential manager, please call the UseDefaultCredentialManager method.";

    private const string FileOnWindowsMessage = "File credential manager implementation is not supported on Windows";

    private const string WindowsOffWindowsMessage = "Windows native credential manager implementation can be used only on Windows";

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultStoreIsSelectedOnEitherPlatform()
    {
        foreach (var isWindows in new[] { true, false })
        {
            var interop = new RecordingTokenCacheInterop();
            var registry = Create(interop, isWindows);

            Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, registry.GetCredentialManager());
            registry.UseDefaultCredentialManager();
            Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, registry.GetCredentialManager());
            Assert.Empty(interop.Kinds());
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WindowsStoreMatchesDefaultOnWindows()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: true);
        var custom = NewManager();
        registry.SetCredentialManager(custom);

        registry.UseWindowsCredentialManager();
        var windows = registry.GetCredentialManager();
        registry.SetCredentialManager(custom);
        registry.UseDefaultCredentialManager();

        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, windows);
        Assert.Same(windows, registry.GetCredentialManager());
        Assert.Equal(
            new[] { TokenCacheKind.Custom, TokenCacheKind.Default, TokenCacheKind.Custom, TokenCacheKind.Default },
            interop.Kinds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void WindowsStoreIsRejectedOffWindows()
    {
        var interop = new RecordingTokenCacheInterop();
        var logger = new RecordingLogger();
        var registry = Create(interop, isWindows: false, logger);
        var custom = NewManager();
        registry.SetCredentialManager(custom);

        var exception = Assert.Throws<PlatformNotSupportedException>(registry.UseWindowsCredentialManager);

        Assert.Equal(WindowsOffWindowsMessage, exception.Message);
        Assert.Contains(logger.Entries, entry => entry.Level == LogLevel.Error && entry.Message == WindowsOffWindowsMessage);
        Assert.Same(custom, registry.GetCredentialManager());
        Assert.Equal(new[] { TokenCacheKind.Custom }, interop.Kinds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FileStoreIsRejectedOnWindows()
    {
        var interop = new RecordingTokenCacheInterop();
        var logger = new RecordingLogger();
        var registry = Create(interop, isWindows: true, logger);

        var fromUse = Assert.Throws<PlatformNotSupportedException>(registry.UseFileCredentialManager);
        var fromSet = Assert.Throws<PlatformNotSupportedException>(() =>
            registry.SetCredentialManager(SfCoreManagedCredentialManager.FileInstance));

        Assert.Equal(FileOnWindowsMessage, fromUse.Message);
        Assert.Equal(FileOnWindowsMessage, fromSet.Message);
        Assert.Equal(2, logger.Entries.Count(entry => entry.Level == LogLevel.Error && entry.Message == FileOnWindowsMessage));
        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, registry.GetCredentialManager());
        Assert.Empty(interop.Kinds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void FileStoreConfiguresFileKindOffWindows()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);

        registry.UseFileCredentialManager();

        Assert.Same(SfCoreManagedCredentialManager.FileInstance, registry.GetCredentialManager());
        Assert.Equal(new[] { TokenCacheKind.File }, interop.Kinds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullManagerIsAnInternalError()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);

        var exception = Assert.Throws<SnowflakeDriverException>(() => registry.SetCredentialManager(null!));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(270001, exception.Error.GetErrorCode());
        Assert.Equal(NullManagerMessage, Assert.Single(exception.Args));
        Assert.Empty(interop.Kinds());
        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, registry.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SettingTheSameInstanceDoesNotConfigureAgain()
    {
        var interop = new RecordingTokenCacheInterop();
        var logger = new RecordingLogger();
        var registry = Create(interop, isWindows: false, logger);
        var custom = NewManager();
        registry.SetCredentialManager(custom);
        logger.Entries.Clear();

        registry.SetCredentialManager(custom);

        Assert.Equal(new[] { TokenCacheKind.Custom }, interop.Kinds());
        Assert.Contains(
            logger.Entries,
            entry => entry.Level == LogLevel.Information && entry.Message.IndexOf("already set", StringComparison.Ordinal) >= 0);
        Assert.Same(custom, registry.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SwitchingStoresConfiguresTheExpectedKinds()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);
        var first = NewManager();
        var second = NewManager();

        registry.SetCredentialManager(first);
        registry.UseDefaultCredentialManager();
        registry.SetCredentialManager(second);
        registry.UseInMemoryCredentialManager();
        registry.UseFileCredentialManager();
        registry.UseDefaultCredentialManager();

        Assert.Equal(
            new[]
            {
                TokenCacheKind.Custom,
                TokenCacheKind.Default,
                TokenCacheKind.Custom,
                TokenCacheKind.Custom,
                TokenCacheKind.File,
                TokenCacheKind.Default,
            },
            interop.Kinds());
        Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, registry.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NativeFailureLeavesTheCurrentManager()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);
        var custom = NewManager();
        registry.SetCredentialManager(custom);
        interop.SetStatus(TokenCacheStatus.InvalidArg);

        var exception = Assert.Throws<SnowflakeDriverException>(registry.UseDefaultCredentialManager);

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
        Assert.Equal(
            "Failed to configure the credential cache (native status InvalidArg). The current credential manager was left unchanged.",
            Assert.Single(exception.Args));
        Assert.Same(custom, registry.GetCredentialManager());
        interop.SetStatus(TokenCacheStatus.Ok);
        registry.UseFileCredentialManager();
        Assert.Same(SfCoreManagedCredentialManager.FileInstance, registry.GetCredentialManager());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DefaultAndFileMarkersRejectDirectCalls()
    {
        foreach (var marker in new[] { SfCoreManagedCredentialManager.DefaultInstance, SfCoreManagedCredentialManager.FileInstance })
        {
            var get = Assert.Throws<NotSupportedException>(() => marker.GetCredentials("key"));
            var save = Assert.Throws<NotSupportedException>(() => marker.SaveCredentials("key", "token"));
            var remove = Assert.Throws<NotSupportedException>(() => marker.RemoveCredentials("key"));

            Assert.Contains("UseInMemoryCredentialManager", get.Message, StringComparison.Ordinal);
            Assert.Contains("SetCredentialManager", get.Message, StringComparison.Ordinal);
            Assert.Contains("UseInMemoryCredentialManager", save.Message, StringComparison.Ordinal);
            Assert.Contains("UseInMemoryCredentialManager", remove.Message, StringComparison.Ordinal);
        }
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LayeredManagerServesTheFallbackAfterThePrimaryLosesTheKey()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);
        var primary = NewManager();
        var fallback = NewManager();
        var layered = new LayeredCredentialManager(primary, fallback);
        registry.SetCredentialManager(layered);

        const string key = "layered-key";
        const string token = "layered-token";
        registry.GetCredentialManager().SaveCredentials(key, token);

        Assert.Same(layered, registry.GetCredentialManager());
        Assert.Equal(token, registry.GetCredentialManager().GetCredentials(key));
        primary.RemoveCredentials(key);
        Assert.Equal(token, registry.GetCredentialManager().GetCredentials(key));
        fallback.RemoveCredentials(key);
        Assert.Equal(string.Empty, registry.GetCredentialManager().GetCredentials(key));
        Assert.Equal(new[] { TokenCacheKind.Custom }, interop.Kinds());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadsLogAtDebug()
    {
        var logger = new RecordingLogger();
        var registry = Create(new RecordingTokenCacheInterop(), isWindows: false, logger);

        registry.GetCredentialManager();

        Assert.Contains(logger.Entries, entry => entry.Level == LogLevel.Debug);
        Assert.DoesNotContain(logger.Entries, entry => entry.Level >= LogLevel.Information);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentUpdatesKeepOneInstalledManager()
    {
        var interop = new RecordingTokenCacheInterop();
        var registry = Create(interop, isWindows: false);
        var managers = Enumerable.Range(0, 8).Select(_ => NewManager()).ToArray();
        var known = new HashSet<ISnowflakeCredentialManager>
        {
            SfCoreManagedCredentialManager.DefaultInstance,
            SfCoreManagedCredentialManager.FileInstance,
            SFCredentialManagerInMemoryImpl.Instance,
        };
        foreach (var manager in managers)
            known.Add(manager);
        var errors = new ConcurrentQueue<Exception>();
        var seen = new ConcurrentBag<ISnowflakeCredentialManager>();
        var workers = new Thread[managers.Length];
        var start = new Barrier(managers.Length);
        for (var id = 0; id < managers.Length; id++)
        {
            var manager = managers[id];
            var index = id;
            workers[id] = new Thread(() =>
            {
                try
                {
                    start.SignalAndWait();
                    for (var n = 0; n < 40; n++)
                    {
                        switch ((index + n) % 4)
                        {
                            case 0:
                                registry.UseDefaultCredentialManager();
                                break;
                            case 1:
                                registry.UseInMemoryCredentialManager();
                                break;
                            case 2:
                                registry.UseFileCredentialManager();
                                break;
                            default:
                                registry.SetCredentialManager(manager);
                                break;
                        }

                        seen.Add(registry.GetCredentialManager());
                    }
                }
                catch (Exception exception)
                {
                    errors.Enqueue(exception);
                }
            });
        }

        foreach (var worker in workers)
            worker.Start();
        var joined = true;
        foreach (var worker in workers)
            joined &= worker.Join(TimeSpan.FromSeconds(15));

        Assert.True(joined);
        Assert.Empty(errors);
        Assert.Contains(registry.GetCredentialManager(), known);
        Assert.All(seen, manager => Assert.Contains(manager, known));
        AssertCurrentMatchesLastConfigure(registry, interop);
    }

    private static void AssertCurrentMatchesLastConfigure(CredentialManagerRegistry registry, RecordingTokenCacheInterop interop)
    {
        var current = registry.GetCredentialManager();
        var kinds = interop.Kinds();
        if (kinds.Length == 0)
        {
            Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, current);
            return;
        }

        switch (kinds[kinds.Length - 1])
        {
            case TokenCacheKind.Default:
                Assert.Same(SfCoreManagedCredentialManager.DefaultInstance, current);
                break;
            case TokenCacheKind.File:
                Assert.Same(SfCoreManagedCredentialManager.FileInstance, current);
                break;
            case TokenCacheKind.Custom:
                Assert.NotSame(SfCoreManagedCredentialManager.DefaultInstance, current);
                Assert.NotSame(SfCoreManagedCredentialManager.FileInstance, current);
                break;
            default:
                Assert.Fail($"Unexpected token cache kind {kinds[kinds.Length - 1]}.");
                break;
        }
    }

    private static CredentialManagerRegistry Create(RecordingTokenCacheInterop interop, bool isWindows, ILogger? logger = null) =>
        new(new SfCoreTokenCacheBridge(interop), () => isWindows, logger ?? NullLogger.Instance);

    private static SFCredentialManagerInMemoryImpl NewManager() =>
        new(NullLogger.Instance);

    private sealed class LayeredCredentialManager : ISnowflakeCredentialManager
    {
        private readonly ISnowflakeCredentialManager _primary;
        private readonly ISnowflakeCredentialManager _fallback;

        public LayeredCredentialManager(ISnowflakeCredentialManager primary, ISnowflakeCredentialManager fallback)
        {
            _primary = primary;
            _fallback = fallback;
        }

        public string GetCredentials(string key)
        {
            var value = _primary.GetCredentials(key);
            return value.Length == 0 ? _fallback.GetCredentials(key) : value;
        }

        public void RemoveCredentials(string key)
        {
            _primary.RemoveCredentials(key);
            _fallback.RemoveCredentials(key);
        }

        public void SaveCredentials(string key, string token)
        {
            _primary.SaveCredentials(key, token);
            _fallback.SaveCredentials(key, token);
        }
    }

    private sealed class RecordingLogger : ILogger
    {
        public List<(LogLevel Level, string Message)> Entries { get; } = [];

        public IDisposable? BeginScope<TState>(TState state)
            where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => true;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) =>
            Entries.Add((logLevel, formatter(state, exception)));
    }
}
