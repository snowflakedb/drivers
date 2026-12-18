using System.Collections.Concurrent;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core.CredentialManager;

namespace Snowflake.Data.Tests.Core.CredentialManager;

[Trait("Category", "Unit")]
public sealed class SFCredentialManagerInMemoryImplTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SavesGetsAndRemoves()
    {
        var manager = NewManager();

        manager.SaveCredentials("mockKey", "token");

        Assert.Equal("token", manager.GetCredentials("mockKey"));
        manager.RemoveCredentials("mockKey");
        Assert.Equal(string.Empty, manager.GetCredentials("mockKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OverwritesAnExistingKey()
    {
        var manager = NewManager();

        manager.SaveCredentials("mockKey", "mockToken1");
        Assert.Equal("mockToken1", manager.GetCredentials("mockKey"));
        manager.SaveCredentials("mockKey", "mockToken2");
        Assert.Equal("mockToken2", manager.GetCredentials("mockKey"));
        manager.RemoveCredentials("mockKey");
        Assert.Equal(string.Empty, manager.GetCredentials("mockKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RemovingAMissingKeyReturnsEmpty()
    {
        var manager = NewManager();

        manager.RemoveCredentials("mockKey");

        Assert.Equal(string.Empty, manager.GetCredentials("mockKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DistinctKeysStayIsolated()
    {
        var manager = NewManager();
        manager.SaveCredentials("key", "token");
        manager.SaveCredentials("anotherKey", "anotherToken");

        Assert.Equal("token", manager.GetCredentials("key"));
        Assert.Equal("anotherToken", manager.GetCredentials("anotherKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LongTokenWithSpecialCharactersRoundTrips()
    {
        var manager = NewManager();
        var token = new string('x', 4096) + "tökën-日本語-😀\r\n\t\"'\\";

        manager.SaveCredentials("mockKey", token);

        Assert.Equal(token, manager.GetCredentials("mockKey"));
        manager.RemoveCredentials("mockKey");
        Assert.Equal(string.Empty, manager.GetCredentials("mockKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingKeyReturnsEmptyString()
    {
        var manager = NewManager();

        manager.RemoveCredentials("fakeKey");

        Assert.Equal(string.Empty, manager.GetCredentials("fakeKey"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullKeyThrowsArgumentNullException()
    {
        var manager = NewManager();

        var get = Assert.Throws<ArgumentNullException>(() => manager.GetCredentials(null!));
        var save = Assert.Throws<ArgumentNullException>(() => manager.SaveCredentials(null!, "token"));
        var remove = Assert.Throws<ArgumentNullException>(() => manager.RemoveCredentials(null!));

        Assert.Equal("key", get.ParamName);
        Assert.Equal("key", save.ParamName);
        Assert.Equal("key", remove.ParamName);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyKeyRoundTrips()
    {
        var manager = NewManager();

        manager.SaveCredentials(string.Empty, "token");

        Assert.Equal("token", manager.GetCredentials(string.Empty));
        manager.RemoveCredentials(string.Empty);
        Assert.Equal(string.Empty, manager.GetCredentials(string.Empty));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullAndEmptyTokensRoundTripAsEmpty()
    {
        var manager = NewManager();

        manager.SaveCredentials("null-token", null!);
        manager.SaveCredentials("empty-token", string.Empty);

        Assert.Equal(string.Empty, manager.GetCredentials("null-token"));
        Assert.Equal(string.Empty, manager.GetCredentials("empty-token"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParameterlessConstructorRoundTrips()
    {
        var manager = new SFCredentialManagerInMemoryImpl();

        manager.SaveCredentials("constructed", "value");

        Assert.Equal("value", manager.GetCredentials("constructed"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SharedInstanceRoundTrips()
    {
        var manager = SFCredentialManagerInMemoryImpl.Instance;

        manager.SaveCredentials("instance-key", "instance-token");

        Assert.Same(manager, SFCredentialManagerInMemoryImpl.Instance);
        Assert.Equal("instance-token", manager.GetCredentials("instance-key"));
        manager.RemoveCredentials("instance-key");
        Assert.Equal(string.Empty, manager.GetCredentials("instance-key"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LogsDoNotContainTheKeyOrTheToken()
    {
        var logger = new RecordingLogger();
        var manager = new SFCredentialManagerInMemoryImpl(logger);
        const string key = "raw-key-do-not-log";
        const string token = "raw-token-do-not-log";

        manager.SaveCredentials(key, token);
        Assert.Equal(token, manager.GetCredentials(key));
        manager.RemoveCredentials(key);
        Assert.Equal(string.Empty, manager.GetCredentials(key));

        Assert.NotEmpty(logger.Messages);
        Assert.All(logger.Messages, message =>
        {
            Assert.DoesNotContain(key, message, StringComparison.Ordinal);
            Assert.DoesNotContain(token, message, StringComparison.Ordinal);
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConcurrentReadsWritesAndRemovesFinish()
    {
        var manager = NewManager();
        const int threads = 8;
        const int iterations = 100;
        var errors = new ConcurrentQueue<Exception>();
        var workers = new Thread[threads];
        var start = new Barrier(threads);
        for (var id = 0; id < threads; id++)
        {
            var threadId = id;
            workers[id] = new Thread(() =>
            {
                try
                {
                    start.SignalAndWait();
                    var key = "key-" + threadId;
                    for (var i = 0; i < iterations; i++)
                    {
                        var token = "token-" + threadId + "-" + i;
                        manager.SaveCredentials(key, token);
                        var stored = manager.GetCredentials(key);
                        if (stored != token)
                            throw new InvalidOperationException("A key written by one thread changed under it.");
                        if (i % 3 == 0)
                            manager.RemoveCredentials(key);
                        var missing = "missing-" + threadId;
                        manager.RemoveCredentials(missing);
                        if (manager.GetCredentials(missing) != string.Empty)
                            throw new InvalidOperationException("A missing key returned a credential.");
                        manager.SaveCredentials("shared", token);
                        if (i % 4 == 0)
                            manager.RemoveCredentials("shared");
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
    }

    private static SFCredentialManagerInMemoryImpl NewManager() =>
        new(NullLogger.Instance);

    private sealed class RecordingLogger : ILogger
    {
        public List<string> Messages { get; } = [];

        public IDisposable? BeginScope<TState>(TState state)
            where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => true;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) =>
            Messages.Add(formatter(state, exception));
    }
}
