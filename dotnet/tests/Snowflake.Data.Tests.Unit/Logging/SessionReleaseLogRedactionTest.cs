using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Core;

namespace Snowflake.Data.Tests.Logging;

[Collection("CustomLogger")]
[Trait("Category", "Unit")]
[Trait("Category", "Logging")]
public sealed class SessionReleaseLogRedactionTest : IDisposable
{
    private const int SessionHandleReleaseFailedEventId = 5001;
    private const int SessionCloseFailedEventId = 5002;

    private readonly ILogger _previous;
    private readonly ExceptionRecordingLogger _logger = new();
    private readonly IDatabaseDriverService _driver = Substitute.For<IDatabaseDriverService>();
    private readonly SnowflakeDbConnectionPool.PartitionRegistry _registry = new(ConnectionPoolConfigParser.Instance);

    public SessionReleaseLogRedactionTest()
    {
        _previous = CustomLoggerHolder.Current;
        SnowflakeDbLoggerConfig.SetCustomLogger(_logger);
        _driver.DatabaseNew(Arg.Any<DatabaseNewRequest>()).Returns(new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = 11, Magic = 1 } });
        _driver.DatabaseNewAsync(Arg.Any<DatabaseNewRequest>(), Arg.Any<CancellationToken>()).Returns(new DatabaseNewResponse { DbHandle = new DatabaseHandle { Id = 11, Magic = 1 } });
        _driver.ConnectionNew(Arg.Any<ConnectionNewRequest>()).Returns(new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = 22, Magic = 2 } });
        _driver.ConnectionNewAsync(Arg.Any<ConnectionNewRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionNewResponse { ConnHandle = new ConnectionHandle { Id = 22, Magic = 2 } });
        _driver.ConnectionSetOptions(Arg.Any<ConnectionSetOptionsRequest>()).Returns(new ConnectionSetOptionsResponse());
        _driver.ConnectionSetOptionsAsync(Arg.Any<ConnectionSetOptionsRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionSetOptionsResponse());
        _driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(new ConnectionInitResponse());
        _driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(new ConnectionGetInfoResponse());
        _driver.ConnectionGetInfoAsync(Arg.Any<ConnectionGetInfoRequest>(), Arg.Any<CancellationToken>()).Returns(new ConnectionGetInfoResponse());
    }

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedConnectionCloseThrowsNoCoreErrorDetail()
    {
        FailEveryRelease();
        var connection = Connection();
        connection.Open();

        var thrown = Assert.Throws<SnowflakeDbException>(connection.Close);

        Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, thrown.ToString(), StringComparison.Ordinal);
        Assert.Equal(ConnectionState.Broken, connection.State);
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedHandleReleaseLogsAndThrowsNoCoreErrorDetail()
    {
        _driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
        _driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(_ => throw CoreFailure());
        _driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(_ => throw CoreFailure());
        var connection = Connection();
        connection.Open();

        var thrown = Assert.Throws<SnowflakeDbException>(connection.Close);

        Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, thrown.ToString(), StringComparison.Ordinal);
        Assert.Equal(ConnectionState.Closed, connection.State);
        Assert.Equal(1, _logger.Entries.Count(entry => entry.Exception is not null && entry.Level == LogLevel.Warning));
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DisposeWithAFailedCloseLogsNoCoreErrorDetail()
    {
        FailEveryRelease();
        var connection = Connection();
        connection.Open();

        connection.Dispose();

        Assert.Equal(ConnectionState.Closed, connection.State);
        Assert.Equal(4, _logger.Entries.Count(entry => entry.Exception is not null && entry.Level == LogLevel.Warning));
        var closeFailed = Assert.Single(_logger.Entries, entry => entry.EventId == SessionCloseFailedEventId && entry.Level == LogLevel.Warning);
        Assert.Equal("Closing a discarded session failed; its handles are released anyway.", closeFailed.Message);
        Assert.Equal(2, _logger.Entries.Count(entry => entry.EventId == SessionHandleReleaseFailedEventId && entry.Level == LogLevel.Warning));
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AFailedOpenWhoseReleasesFailLogsNoCoreErrorDetail()
    {
        _driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ => throw CoreFailure());
        _driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(_ => throw CoreFailure());
        _driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(_ => throw CoreFailure());
        var connection = Connection();

        var thrown = Assert.ThrowsAny<SnowflakeDbException>(connection.Open);

        Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, thrown.ToString(), StringComparison.Ordinal);
        Assert.Equal(2, _logger.Entries.Count(entry => entry.Exception is not null && entry.Level == LogLevel.Warning));
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task AFailedOpenAsyncWhoseReleasesFailLogsNoCoreErrorDetailAsync()
    {
        _driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionInitResponse>(CoreFailure()));
        _driver.ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionReleaseResponse>(CoreFailure()));
        _driver.DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<DatabaseReleaseResponse>(CoreFailure()));
        var connection = Connection();

        var thrown = await Assert.ThrowsAnyAsync<SnowflakeDbException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false);

        Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, thrown.ToString(), StringComparison.Ordinal);
        Assert.Equal(2, _logger.Entries.Count(entry => entry.Exception is not null && entry.Level == LogLevel.Warning));
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnOpenThatFinishesAfterDisposeLogsItsFailedLogoutOnceAsync(bool openAsync)
    {
        var connection = Connection();
        _driver.ConnectionInit(Arg.Any<ConnectionInitRequest>()).Returns(_ =>
        {
            connection.Dispose();
            return new ConnectionInitResponse();
        });
        _driver.ConnectionInitAsync(Arg.Any<ConnectionInitRequest>(), Arg.Any<CancellationToken>()).Returns(_ =>
        {
            connection.Dispose();
            return Task.FromResult(new ConnectionInitResponse());
        });
        _driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw CoreFailure());
        _driver.ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>())
            .Returns(Task.FromException<ConnectionCloseResponse>(CoreFailure()));

        var thrown = openAsync
            ? await Assert.ThrowsAsync<SnowflakeConnectionException>(() => connection.OpenAsync(CancellationToken.None)).ConfigureAwait(false)
            : Assert.Throws<SnowflakeConnectionException>(connection.Open);

        Assert.Equal(SFError.CONNECTION_CLOSED_WHILE_OPENING.GetErrorCode(), thrown.ErrorCode);
        Assert.Equal("08006", thrown.SqlState);

        var logged = Assert.Single(_logger.Entries, entry => entry.Exception is not null && entry.Level == LogLevel.Warning);
        Assert.Equal(SessionCloseFailedEventId, logged.EventId);
        Assert.Equal(0, _registry.CurrentPoolSize());
        if (openAsync)
        {
            await _driver.Received(1).ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
            await _driver.Received(1).ConnectionReleaseAsync(Arg.Any<ConnectionReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
            await _driver.Received(1).DatabaseReleaseAsync(Arg.Any<DatabaseReleaseRequest>(), Arg.Any<CancellationToken>()).ConfigureAwait(false);
            _driver.DidNotReceive().ConnectionClose(Arg.Any<ConnectionCloseRequest>());
            _driver.DidNotReceive().ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
            _driver.DidNotReceive().DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
        }
        else
        {
            _driver.Received(1).ConnectionClose(Arg.Any<ConnectionCloseRequest>());
            _driver.Received(1).ConnectionRelease(Arg.Any<ConnectionReleaseRequest>());
            _driver.Received(1).DatabaseRelease(Arg.Any<DatabaseReleaseRequest>());
            _ = _driver.DidNotReceive().ConnectionCloseAsync(Arg.Any<ConnectionCloseRequest>(), Arg.Any<CancellationToken>());
        }
        AssertNoCoreErrorDetailLogged();
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AnUnreadableSessionContextOnCloseLogsNoCoreErrorDetail()
    {
        var reads = 0;
        _driver.ConnectionGetInfo(Arg.Any<ConnectionGetInfoRequest>()).Returns(_ => ++reads == 1 ? new ConnectionGetInfoResponse() : throw CoreFailure());
        _driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(new ConnectionCloseResponse());
        _driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(new ConnectionReleaseResponse());
        _driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(new DatabaseReleaseResponse());
        var connection = new SnowflakeDbConnection(_driver, "account=redaction;minPoolSize=0", _registry);
        connection.Open();

        connection.Close();

        Assert.Equal(0, _registry.CurrentPoolSize());
        Assert.Equal(1, _logger.Entries.Count(entry => entry.Exception is not null && entry.Level == LogLevel.Warning));
        AssertNoCoreErrorDetailLogged();
    }

    private static ServiceException CoreFailure() => new(UniversalCoreErrorDetails.Error());

    private SnowflakeDbConnection Connection() => new(_driver, "account=redaction;poolingEnabled=false", _registry);

    private void FailEveryRelease()
    {
        _driver.ConnectionClose(Arg.Any<ConnectionCloseRequest>()).Returns(_ => throw CoreFailure());
        _driver.ConnectionRelease(Arg.Any<ConnectionReleaseRequest>()).Returns(_ => throw CoreFailure());
        _driver.DatabaseRelease(Arg.Any<DatabaseReleaseRequest>()).Returns(_ => throw CoreFailure());
    }

    private void AssertNoCoreErrorDetailLogged() =>
        Assert.All(_logger.Entries, entry =>
        {
            Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, entry.Message, StringComparison.Ordinal);
            Assert.DoesNotContain(UniversalCoreErrorDetails.Marker, entry.Exception ?? string.Empty, StringComparison.Ordinal);
        });

    private sealed class ExceptionRecordingLogger : ILogger
    {
        public List<(LogLevel Level, int EventId, string Message, string? Exception)> Entries { get; } = [];

        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => logLevel != LogLevel.None;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            lock (Entries)
                Entries.Add((logLevel, eventId.Id, formatter(state, exception), exception?.ToString()));
        }
    }
}
