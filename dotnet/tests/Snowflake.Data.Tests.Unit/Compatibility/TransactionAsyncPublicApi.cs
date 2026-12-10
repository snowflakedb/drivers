using System.Data.Common;

namespace Snowflake.Data.Tests;

internal static class TransactionAsyncPublicApi
{
#if NETFRAMEWORK
    internal static readonly string[] Members = [];
#else
    internal static readonly string[] Members =
    [
        $"M:{nameof(DbTransaction.CommitAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(DbTransaction.RollbackAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(DbTransaction.DisposeAsync)}()",
    ];
#endif
}
