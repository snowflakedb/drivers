using System.Data.Common;
using Snowflake.Data.Client;

namespace Snowflake.Data.Tests.Assertions;

public enum ConnectionFailureKind
{
    InvalidParameterValue,
    MissingParameter,
    AuthenticationError,
    LoginError,
}

public static class ConnectionOpenAssert
{
    public static Exception Throws(
        Action open,
        ConnectionFailureKind expectedKind,
        int? oldDriverErrorCode = null,
        int? newDriverVendorCode = null)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            return DbExceptionAssert.Throws(open, errorCode: oldDriverErrorCode);

        var exception = Assert.ThrowsAny<DbException>(open);
        switch (expectedKind)
        {
            case ConnectionFailureKind.AuthenticationError:
            case ConnectionFailureKind.LoginError:
                Assert.IsType<SnowflakeAuthenticationException>(exception);
                break;
            case ConnectionFailureKind.InvalidParameterValue:
            case ConnectionFailureKind.MissingParameter:
                Assert.IsType<SnowflakeConfigurationException>(exception);
                break;
            default:
                throw new ArgumentOutOfRangeException(nameof(expectedKind), expectedKind, null);
        }

        if (newDriverVendorCode is not null)
            DbExceptionAssert.HasErrorCode(exception, newDriverVendorCode.Value);
        return exception;
    }
}
