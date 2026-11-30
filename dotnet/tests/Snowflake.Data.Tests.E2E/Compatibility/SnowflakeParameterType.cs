extern alias OldDriver;
using System.Data.Common;
using NewSFDataType = Snowflake.Data.Core.SFDataType;
using NewSnowflakeDbParameter = Snowflake.Data.Client.SnowflakeDbParameter;
using OldSFDataType = OldDriver::Snowflake.Data.Core.SFDataType;
using OldSnowflakeDbParameter = OldDriver::Snowflake.Data.Client.SnowflakeDbParameter;

namespace Snowflake.Data.Tests.E2E;

internal static class SnowflakeParameterType
{
    public static void Set(DbParameter parameter, string sfDataType)
    {
        switch (parameter)
        {
            case OldSnowflakeDbParameter oldParameter:
                oldParameter.SFDataType = (OldSFDataType)Enum.Parse(typeof(OldSFDataType), sfDataType);
                break;
            case NewSnowflakeDbParameter newParameter:
                newParameter.SFDataType = (NewSFDataType)Enum.Parse(typeof(NewSFDataType), sfDataType);
                break;
            default:
                throw new ArgumentException($"{parameter.GetType()} is not a Snowflake parameter", nameof(parameter));
        }
    }
}
