using System.Data.Common;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Proto;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class PublicExceptionFactoryTest
{
    private const string QueryId = "01bf4a3e-0001-2c4f-0000-00a1b2c3d4e5";

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)ErrorKind.AuthenticationError, (int)IoClass.Unspecified, null, typeof(SnowflakeAuthenticationException))]
    [InlineData((int)ErrorKind.LoginError, (int)IoClass.Unspecified, null, typeof(SnowflakeAuthenticationException))]
    [InlineData((int)ErrorKind.LoginError, (int)IoClass.Unspecified, 390100, typeof(SnowflakeAuthenticationException))]
    [InlineData((int)ErrorKind.Unspecified, (int)IoClass.Unspecified, 390120, typeof(SnowflakeAuthenticationException))]
    [InlineData((int)ErrorKind.QueryFailed, (int)IoClass.Unspecified, 390318, typeof(SnowflakeAuthenticationException))]
    [InlineData((int)ErrorKind.QueryFailed, (int)IoClass.Unspecified, 390111, typeof(SnowflakeConnectionException))]
    [InlineData((int)ErrorKind.MissingParameter, (int)IoClass.Unspecified, null, typeof(SnowflakeConfigurationException))]
    [InlineData((int)ErrorKind.InvalidParameterValue, (int)IoClass.Unspecified, null, typeof(SnowflakeConfigurationException))]
    [InlineData((int)ErrorKind.LocalFileNotFound, (int)IoClass.Unspecified, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.RemoteFileNotFound, (int)IoClass.Unspecified, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.AmbiguousRemoteFile, (int)IoClass.Unspecified, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.UnsupportedCompression, (int)IoClass.Unspecified, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.FileUpload, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.FileDownload, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.NoSpaceLeft, null, typeof(SnowflakeFileTransferException))]
    [InlineData((int)ErrorKind.NotImplemented, (int)IoClass.Unspecified, null, typeof(SnowflakeNotSupportedException))]
    [InlineData((int)ErrorKind.QueryFailed, (int)IoClass.Unspecified, 1003, typeof(SnowflakeQueryException))]
    [InlineData((int)ErrorKind.QueryFailed, (int)IoClass.Unspecified, null, typeof(SnowflakeQueryException))]
    [InlineData((int)ErrorKind.Unspecified, (int)IoClass.Unspecified, 606, typeof(SnowflakeQueryException))]
    [InlineData((int)ErrorKind.Unspecified, (int)IoClass.Unspecified, 0, typeof(SnowflakeQueryException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.Network, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.Generic, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.Io, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.InternalError, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.InvalidArgument, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.Timeout, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.StageBinding, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    [InlineData((int)ErrorKind.Unspecified, (int)IoClass.Unspecified, null, typeof(SnowflakeDbException))]
    public void CoreErrorBecomesThePublicExceptionOfItsKind(int kind, int ioClass, int? vendorCode, Type expected)
    {
        var error = new DriverException { Message = "failure", Kind = (ErrorKind)kind, SqlState = "08001", QueryId = QueryId };
        if (ioClass != (int)IoClass.Unspecified)
            error.IoClass = (IoClass)ioClass;
        if (vendorCode is { } code)
            error.VendorCode = code;

        var exception = SnowflakeException.FromCore(new ServiceException(error)).ToPublicException();

        Assert.IsType(expected, exception);
        var snowflakeDbException = (SnowflakeDbException)exception;
        Assert.Equal(vendorCode ?? SFError.INTERNAL_ERROR.GetErrorCode(), snowflakeDbException.ErrorCode);
        Assert.Equal(vendorCode is null ? null : "08001", snowflakeDbException.SqlState);
        Assert.Equal(QueryId, snowflakeDbException.QueryId);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(SFError.OAUTH_TOKEN_REQUEST_ERROR, typeof(SnowflakeAuthenticationException))]
    [InlineData(SFError.JWT_ERROR_READING_PK, typeof(SnowflakeAuthenticationException))]
    [InlineData(SFError.EXT_AUTHN_DENIED, typeof(SnowflakeAuthenticationException))]
    [InlineData(SFError.ID_TOKEN_INVALID, typeof(SnowflakeAuthenticationException))]
    [InlineData(SFError.SESSION_GONE, typeof(SnowflakeConnectionException))]
    [InlineData(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, typeof(SnowflakeConnectionException))]
    [InlineData(SFError.INVALID_CONNECTION_STRING, typeof(SnowflakeConfigurationException))]
    [InlineData(SFError.MISSING_CONNECTION_PROPERTY, typeof(SnowflakeConfigurationException))]
    [InlineData(SFError.UNKNOWN_AUTHENTICATOR, typeof(SnowflakeConfigurationException))]
    [InlineData(SFError.TLS_CONFIGURATION_NOT_SUPPORTED, typeof(SnowflakeConfigurationException))]
    [InlineData(SFError.IO_ERROR_ON_GETPUT_COMMAND, typeof(SnowflakeFileTransferException))]
    [InlineData(SFError.INVALID_DATA_CONVERSION, typeof(SnowflakeDataConversionException))]
    [InlineData(SFError.STRUCTURED_TYPE_READ_DETAILED_ERROR, typeof(SnowflakeDataConversionException))]
    [InlineData(SFError.UNSUPPORTED_FEATURE, typeof(SnowflakeNotSupportedException))]
    [InlineData(SFError.UNSUPPORTED_DOTNET_TYPE, typeof(SnowflakeNotSupportedException))]
    [InlineData(SFError.INTERNAL_ERROR, typeof(SnowflakeDbException))]
    [InlineData(SFError.COLUMN_INDEX_OUT_OF_BOUND, typeof(SnowflakeDbException))]
    [InlineData(SFError.DATA_READER_NO_CURRENT_ROW, typeof(SnowflakeDbException))]
    [InlineData(SFError.STATEMENT_ALREADY_RUNNING_QUERY, typeof(SnowflakeDbException))]
    [InlineData(SFError.CREDENTIAL_WRITE_ERROR, typeof(SnowflakeDbException))]
    public void DriverErrorBecomesThePublicExceptionOfItsKind(SFError error, Type expected)
    {
        var carrier = new SnowflakeDriverException(error, QueryId, "a", "b", "c");

        var exception = carrier.ToPublicException();

        Assert.IsType(expected, exception);
        var snowflakeDbException = (SnowflakeDbException)exception;
        Assert.Equal(error.GetErrorCode(), snowflakeDbException.ErrorCode);
        Assert.Null(snowflakeDbException.SqlState);
        Assert.Equal(QueryId, snowflakeDbException.QueryId);
        Assert.Equal($"Error: {error.FormatMessage("a", "b", "c")} SqlState: , VendorCode: {error.GetErrorCode()}, QueryId: {QueryId}", snowflakeDbException.Message);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)ErrorKind.QueryFailed, 390112)]
    [InlineData((int)ErrorKind.AuthenticationError, 390112)]
    public void SessionThatCannotBeRenewedRequiresReauthentication(int kind, int vendorCode)
    {
        var error = new DriverException { Message = "session expired", Kind = (ErrorKind)kind, VendorCode = vendorCode, ReauthenticationRequired = true };

        var exception = Assert.IsAssignableFrom<SnowflakeConnectionException>(SnowflakeException.FromCore(new ServiceException(error)).ToPublicException());

        Assert.True(exception.RequiresReauthentication);
        Assert.Equal(vendorCode, exception.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConnectionFailureThatCanBeRenewedDoesNotRequireReauthentication()
    {
        var exception = Assert.IsType<SnowflakeConnectionException>(new SnowflakeDriverException(SFError.SESSION_GONE, null).ToPublicException());

        Assert.False(exception.RequiresReauthentication);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData((int)ErrorKind.Io, (int)IoClass.Network, true)]
    [InlineData((int)ErrorKind.Timeout, (int)IoClass.Unspecified, true)]
    [InlineData((int)ErrorKind.Io, (int)IoClass.Generic, false)]
    [InlineData((int)ErrorKind.Io, (int)IoClass.FileUpload, false)]
    [InlineData((int)ErrorKind.QueryFailed, (int)IoClass.Unspecified, false)]
    [InlineData((int)ErrorKind.LoginError, (int)IoClass.Unspecified, false)]
    [InlineData((int)ErrorKind.InternalError, (int)IoClass.Unspecified, false)]
    public void OnlyNetworkFailuresAndTimeoutsAreTransient(int kind, int ioClass, bool expected)
    {
        var isTransient = typeof(DbException).GetProperty("IsTransient");
        Skip.When(isTransient is null, "DbException has no IsTransient property before .NET 6");
        var error = new DriverException { Message = "failure", Kind = (ErrorKind)kind };
        if (ioClass != (int)IoClass.Unspecified)
            error.IoClass = (IoClass)ioClass;

        var exception = SnowflakeException.FromCore(new ServiceException(error)).ToPublicException();

        Assert.Equal(expected, isTransient!.GetValue(exception));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DriverErrorsAreNotTransient()
    {
        var isTransient = typeof(DbException).GetProperty("IsTransient");
        Skip.When(isTransient is null, "DbException has no IsTransient property before .NET 6");

        Assert.Equal(false, isTransient!.GetValue(new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, "x").ToPublicException()));
        Assert.Equal(false, isTransient.GetValue(new SnowflakeDbException(SFError.REQUEST_TIMEOUT, 30)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CancelledCoreErrorStillSurfacesAsOperationCanceledExceptionWrappingThePlainException()
    {
        var carrier = new SnowflakeCancellationException(SFError.QUERY_CANCELLED, QueryId, null);

        var exception = Assert.IsType<OperationCanceledException>(carrier.ToPublicException());

        var inner = Assert.IsType<SnowflakeDbException>(exception.InnerException);
        Assert.Equal(SFError.QUERY_CANCELLED.GetErrorCode(), inner.ErrorCode);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ServerCancellationOfARunningQueryIsAQueryException()
    {
        var carrier = new SnowflakeServerException("57014", 604, "SQL execution canceled", QueryId);

        var exception = Assert.IsType<SnowflakeQueryException>(carrier.ToPublicException());

        Assert.Equal(604, exception.ErrorCode);
        Assert.Equal("57014", exception.SqlState);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EverySubclassIsCaughtAsSnowflakeDbException()
    {
        var subclasses = typeof(SnowflakeDbException).Assembly.GetTypes()
            .Where(type => type.IsPublic && type != typeof(SnowflakeDbException) && typeof(DbException).IsAssignableFrom(type))
            .ToList();

        Assert.Equal(7, subclasses.Count);
        Assert.All(subclasses, type => Assert.True(typeof(SnowflakeDbException).IsAssignableFrom(type), type.Name));
    }
}
