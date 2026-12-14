extern alias OldDriver;
using System.Data.Common;
using Snowflake.Data.Tests.Compatibility;
using NewSnowflakeDbException = Snowflake.Data.Client.SnowflakeDbException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.E2E;

internal static class MultiStatementErrorAssert
{
    private const int CountMismatchErrorCode = 8;
    private const string FeatureNotSupportedSqlState = "0A000";
    private const int BindVariableNotSetErrorCode = 100132;
    private const string BindVariableNotSetSqlState = "P0000";

    internal static void CountMismatch(DbException thrown) =>
        AssertDiagnostics(thrown, CountMismatchErrorCode, FeatureNotSupportedSqlState);

    internal static void BindVariableNotSet(DbException thrown)
    {
        AssertDiagnostics(thrown, BindVariableNotSetErrorCode, BindVariableNotSetSqlState);
        Assert.Matches("(?i)bind", thrown.Message);
    }

    private static void AssertDiagnostics(DbException thrown, int expectedErrorCode, string expectedSqlState)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var old = Assert.IsType<OldSnowflakeDbException>(thrown);
            Assert.Equal(expectedErrorCode, old.ErrorCode);
            Assert.Equal(expectedSqlState, old.SqlState);
            return;
        }

        var current = Assert.IsAssignableFrom<NewSnowflakeDbException>(thrown);
        Assert.Equal(expectedErrorCode, current.ErrorCode);
        Assert.Equal(expectedSqlState, current.SqlState);
    }
}
