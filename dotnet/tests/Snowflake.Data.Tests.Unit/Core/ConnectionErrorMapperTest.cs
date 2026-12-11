using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Unit.Core;

[Trait("Category", "Unit")]
public sealed class ConnectionErrorMapperTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)ErrorKind.MissingParameter, SFError.MISSING_CONNECTION_PROPERTY, "account")]
    [InlineData((int)ErrorKind.InvalidParameterValue, SFError.INVALID_CONNECTION_STRING, "rejected")]
    [InlineData((int)ErrorKind.InvalidArgument, SFError.INVALID_CONNECTION_STRING, "rejected")]
    public void ConnectionErrorsAreMappedByKind(int kind, SFError expected, string argument)
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException { Kind = (ErrorKind)kind, Message = "rejected", Parameter = "account" }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(expected, carrier.Error);
        Assert.Equal([argument], carrier.Args);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)ErrorKind.InvalidParameterValue)]
    [InlineData((int)ErrorKind.InvalidArgument)]
    public void InvalidValueKeepsQueryIdAndRootCause(int kind)
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = (ErrorKind)kind,
            Message = "rejected",
            RootCause = "bad port",
            QueryId = "01b2c3d4-0000-0000-0000-000000000001",
        }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.INVALID_CONNECTION_STRING, carrier.Error);
        Assert.Equal(["rejected. bad port"], carrier.Args);
        Assert.Equal("01b2c3d4-0000-0000-0000-000000000001", carrier.QueryId);
        Assert.Null(carrier.InnerException);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingParameterKeepsQueryIdAndNamesParameter()
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = ErrorKind.MissingParameter,
            Message = "Missing parameter",
            RootCause = "user is empty",
            Parameter = "user",
            QueryId = "01b2c3d4-0000-0000-0000-000000000002",
        }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(["user"], carrier.Args);
        Assert.Equal("01b2c3d4-0000-0000-0000-000000000002", carrier.QueryId);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingParameterWithoutNameUsesMessage()
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException { Kind = ErrorKind.MissingParameter, Message = "Missing parameter" }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.MISSING_CONNECTION_PROPERTY, carrier.Error);
        Assert.Equal(["Missing parameter"], carrier.Args);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AuthenticatorParameterNameIgnoresCase()
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = ErrorKind.InvalidParameterValue,
            Message = "not supported",
            Parameter = "AUTHENTICATOR",
            ParameterValue = "Unknown_Auth",
        }));

        Assert.Equal(SFError.UNKNOWN_AUTHENTICATOR, Assert.IsType<SnowflakeDriverException>(exception).Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InvalidAuthenticatorWithoutValueNamesLowerCasedMessage()
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = ErrorKind.InvalidParameterValue,
            Message = "Not Supported",
            Parameter = "authenticator",
        }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.UNKNOWN_AUTHENTICATOR, carrier.Error);
        Assert.Equal(["not supported"], carrier.Args);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void OtherKindsAreMappedAsAnyCoreError()
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException { Kind = ErrorKind.InternalError, Message = "boom" }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.INTERNAL_ERROR, carrier.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InvalidAuthenticatorIsUnknownAuthenticatorNamingLowerCasedValue()
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = ErrorKind.InvalidParameterValue,
            Message = "not supported",
            Parameter = "authenticator",
            ParameterValue = "Unknown_Auth",
        }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.UNKNOWN_AUTHENTICATOR, carrier.Error);
        Assert.Equal(["unknown_auth"], carrier.Args);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("private_key")]
    [InlineData("private_key_file")]
    public void InvalidPrivateKeyIsErrorReadingPrivateKey(string parameter)
    {
        var exception = ConnectionErrorMapper.FromCore(new ServiceException(new DriverException
        {
            Kind = ErrorKind.InvalidParameterValue,
            Message = "could not decode",
            Parameter = parameter,
        }));

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.JWT_ERROR_READING_PK, carrier.Error);
        Assert.Equal([parameter, "could not decode"], carrier.Args);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AuthenticationTimeoutIsBrowserResponseTimeoutNamingTheSeconds()
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException
            {
                Kind = ErrorKind.AuthenticationError,
                Message = "Authentication timeout exceeded",
                Parameter = "authentication_timeout",
            }),
            "10");

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.Equal(SFError.BROWSER_RESPONSE_TIMEOUT, carrier.Error);
        Assert.Equal(["10"], carrier.Args);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AuthenticationErrorWithoutParameterIsMappedAsAnyCoreError()
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException { Kind = ErrorKind.AuthenticationError, Message = "denied" }),
            "10");

        var carrier = Assert.IsType<SnowflakeDriverException>(exception);
        Assert.NotEqual(SFError.BROWSER_RESPONSE_TIMEOUT, carrier.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MissingPrivateKeyParameterKeepsMissingPropertyCode()
    {
        var exception = ConnectionErrorMapper.FromCore(
            new ServiceException(new DriverException { Kind = ErrorKind.MissingParameter, Message = "missing", Parameter = "private_key" }));

        Assert.Equal(SFError.MISSING_CONNECTION_PROPERTY, Assert.IsType<SnowflakeDriverException>(exception).Error);
    }
}
