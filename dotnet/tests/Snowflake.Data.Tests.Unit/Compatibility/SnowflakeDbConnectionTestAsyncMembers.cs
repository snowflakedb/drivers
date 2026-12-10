#if !NETFRAMEWORK
using System.Collections.Concurrent;
using System.Data;
using System.Text;
using Google.Protobuf;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using NSubstitute.Extensions;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests;

[Trait("Category", "Unit")]
public sealed partial class SnowflakeDbConnectionTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginTransactionAsyncWhileTransactionActiveThrowsTransactionAlreadyActiveAsync()
    {
        using var connection = NewOpenConnection();
        using var first = await connection.BeginTransactionAsync().ConfigureAwait(false);

        var exception = await Assert.ThrowsAnyAsync<SnowflakeDbException>(async () => await connection.BeginTransactionAsync().ConfigureAwait(false)).ConfigureAwait(false);

        Assert.Equal(270077, exception.ErrorCode);
        Assert.Equal(1, InnerCalls(nameof(ISnowflakeTransaction.BeginAsync)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task BeginTransactionAsyncWithCancelledTokenSendsNothingAsync()
    {
        using var connection = NewOpenConnection();
        using var cancellation = new CancellationTokenSource();
        await cancellation.CancelAsync().ConfigureAwait(false);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(async () => await connection.BeginTransactionAsync(cancellation.Token).ConfigureAwait(false)).ConfigureAwait(false);

        Assert.Equal(0, InnerCalls(nameof(ISnowflakeTransaction.BeginAsync)));
        Assert.False(connection.HasActiveExplicitTransaction());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public async Task FailedBeginAsyncReleasesClaimAsync()
    {
        using var connection = NewOpenConnection();
        _beginFailure = new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, null, "begin rejected");

        var exception = await Assert.ThrowsAnyAsync<SnowflakeDbException>(async () => await connection.BeginTransactionAsync().ConfigureAwait(false)).ConfigureAwait(false);
        Assert.False(connection.HasActiveExplicitTransaction());
        _beginFailure = null;
        using var transaction = await connection.BeginTransactionAsync().ConfigureAwait(false);

        Assert.Equal(SFError.INTERNAL_ERROR.GetErrorCode(), exception.ErrorCode);
        Assert.True(connection.HasActiveExplicitTransaction());
    }
}
#endif
