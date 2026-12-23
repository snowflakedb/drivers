extern alias OldDriver;
using System.Security;
using Snowflake.Data.Tests.Compatibility;
using NewSnowflakeDbConnectionPool = Snowflake.Data.Client.SnowflakeDbConnectionPool;
using OldSnowflakeDbConnectionPool = OldDriver::Snowflake.Data.Client.SnowflakeDbConnectionPool;

namespace Snowflake.Data.Tests.E2E;

public static class PoolSize
{
    public static int Of(string connectionString) =>
        TestDriver.Current == TestDriver.Kind.Old
            ? OldSnowflakeDbConnectionPool.GetPool(connectionString).GetCurrentPoolSize()
            : NewSnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString);

    public static int Of(string connectionString, SecureString? password) =>
        TestDriver.Current == TestDriver.Kind.Old
            ? OldSnowflakeDbConnectionPool.GetPool(connectionString, password!).GetCurrentPoolSize()
            : NewSnowflakeDbConnectionPool.GetCurrentPoolSize(connectionString, password);

    public static void ClearAllPools()
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            OldSnowflakeDbConnectionPool.ClearAllPools();
        else
            NewSnowflakeDbConnectionPool.ClearAllPools();
    }
}
