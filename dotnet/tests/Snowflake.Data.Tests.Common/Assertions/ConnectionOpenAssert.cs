using System.Data.Common;
using Snowflake.Data.Client;

namespace Snowflake.Data.Tests.Assertions;

public enum ConnectionFailureKind
{
    InvalidParameterValue,
    MissingParameter,
    AuthenticationError,
}

public static class ConnectionOpenAssert
{
    public static Exception Throws(Action open, ConnectionFailureKind expectedKind)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            return DbExceptionAssert.Throws(open);

        var exception = Assert.ThrowsAny<DbException>(open);
        switch (expectedKind)
        {
            case ConnectionFailureKind.AuthenticationError:
                Assert.IsType<SnowflakeAuthenticationException>(exception);
                break;
            case ConnectionFailureKind.InvalidParameterValue:
            case ConnectionFailureKind.MissingParameter:
                Assert.IsType<SnowflakeConfigurationException>(exception);
                break;
            default:
                throw new ArgumentOutOfRangeException(nameof(expectedKind), expectedKind, null);
        }

        return exception;
    }
}
