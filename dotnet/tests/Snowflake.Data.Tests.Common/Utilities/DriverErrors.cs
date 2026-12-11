using System.Data.Common;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Utilities;

public static class DriverErrors
{
    // TODO(SNOW-4382591): the new driver throws ServiceException from Open; the legacy driver throws SnowflakeDbException.
    public static bool IsDriverError(Exception exception) => exception is DbException or ServiceException;

    public static bool HasVendorCode(Exception exception, int vendorCode) => exception switch
    {
        DbException dbException => dbException.ErrorCode == vendorCode,
        ServiceException serviceException => serviceException.Error.HasVendorCode && serviceException.Error.VendorCode == vendorCode,
        _ => false,
    };
}
