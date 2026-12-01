using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Assertions;

public enum ConnectionFailureKind
{
    InvalidParameterValue,
    MissingParameter,
    AuthenticationError,
}

public static class ConnectionOpenAssert
{
    // TODO(SNOW-4382591): the new driver throws ServiceException from Open; the legacy driver throws SnowflakeDbException.
    public static Exception Throws(Action open, ConnectionFailureKind expectedKind)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            return DbExceptionAssert.Throws(open);

        var exception = Assert.Throws<ServiceException>(open);
        ServiceExceptionAssert.HasErrorKind(exception, ToErrorKind(expectedKind));
        return exception;
    }

    private static ErrorKind ToErrorKind(ConnectionFailureKind kind) => kind switch
    {
        ConnectionFailureKind.InvalidParameterValue => ErrorKind.InvalidParameterValue,
        ConnectionFailureKind.MissingParameter => ErrorKind.MissingParameter,
        ConnectionFailureKind.AuthenticationError => ErrorKind.AuthenticationError,
        _ => throw new ArgumentOutOfRangeException(nameof(kind), kind, null),
    };
}
