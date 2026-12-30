using System.Data.Common;
using System.Diagnostics;
using System.Reflection;
using System.Security;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Telemetry;
using Snowflake.Data.Tests.ArchitectureInvariantTests.Metadata;
using Snowflake.Data.Tests.ArchitectureInvariantTests.Utils;
using Snowflake.Data.Tests.Assertions;
using Snowflake.Data.Tests.Compatibility;

// GetPool and SnowflakeDbSessionPool are obsolete. This file reflects over them.
#pragma warning disable CS0618

namespace Snowflake.Data.Tests.ArchitectureInvariantTests;

[Trait("Category", "Architecture")]
[Trait("Category", "Unit")]
public sealed class PublicApiTest
{
    private const string PoolKeyParams =
        $"{nameof(String)}, {nameof(SecureString)}, {nameof(SecureString)}, {nameof(SecureString)}";

    private static readonly HashSet<string> SnowflakeDbConnectionPublicApi =
    [
        "C:()",
        $"C:({nameof(String)})",
        $"P:get_{nameof(DbConnection.ConnectionString)}()",
        $"P:set_{nameof(DbConnection.ConnectionString)}({nameof(String)})",
        $"P:get_{nameof(DbConnection.Database)}()",
        $"P:get_{nameof(DbConnection.DataSource)}()",
        $"P:get_{nameof(DbConnection.ServerVersion)}()",
        $"P:get_{nameof(DbConnection.ConnectionTimeout)}()",
        $"P:get_{nameof(DbConnection.State)}()",
        $"P:get_{nameof(SnowflakeDbConnection.SessionId)}()",
        $"M:{nameof(DbConnection.ChangeDatabase)}({nameof(String)})",
        $"M:ChangeDatabaseAsync({nameof(String)}, {nameof(CancellationToken)})",
        $"M:{nameof(DbConnection.Open)}()",
        $"M:{nameof(DbConnection.OpenAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(DbConnection.Close)}()",
        $"P:get_{nameof(ISnowflakeDbConnection.Password)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Password)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.Passcode)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Passcode)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.OAuthClientSecret)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.OAuthClientSecret)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.Token)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Token)}({nameof(SecureString)})",
        $"M:{nameof(ISnowflakeDbConnection.IsOpen)}()",
        $"M:{nameof(ISnowflakeDbConnection.PreventPooling)}()",
        $"M:{nameof(ISnowflakeDbConnection.CloseAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(ISnowflakeDbConnection.IsStillRunning)}({nameof(QueryStatus)})",
        $"M:{nameof(ISnowflakeDbConnection.IsAnError)}({nameof(QueryStatus)})",
    ];

    private static readonly HashSet<string> SnowflakeDbConnectionStringBuilderPublicApi =
    [
        "C:()",
        $"P:get_Item({nameof(String)})",
        $"P:set_Item({nameof(String)}, {nameof(Object)})",
        $"M:{nameof(SnowflakeDbConnectionStringBuilder.Remove)}({nameof(String)})",
        $"M:{nameof(SnowflakeDbConnectionStringBuilder.ContainsKey)}({nameof(String)})",
        $"M:{nameof(SnowflakeDbConnectionStringBuilder.TryGetValue)}({nameof(String)}, {nameof(Object)}&)",
    ];

    private static readonly HashSet<string> ISnowflakeDbConnectionPublicApi =
    [
        $"P:get_{nameof(ISnowflakeDbConnection.Password)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Password)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.Passcode)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Passcode)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.OAuthClientSecret)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.OAuthClientSecret)}({nameof(SecureString)})",
        $"P:get_{nameof(ISnowflakeDbConnection.Token)}()",
        $"P:set_{nameof(ISnowflakeDbConnection.Token)}({nameof(SecureString)})",
        $"M:{nameof(ISnowflakeDbConnection.IsOpen)}()",
        $"M:{nameof(ISnowflakeDbConnection.PreventPooling)}()",
        $"M:{nameof(ISnowflakeDbConnection.CloseAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(ISnowflakeDbConnection.IsStillRunning)}({nameof(QueryStatus)})",
        $"M:{nameof(ISnowflakeDbConnection.IsAnError)}({nameof(QueryStatus)})",
        $"M:{nameof(ISnowflakeDbConnection.OpenAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(ISnowflakeDbConnection.CreateCommand)}()",
    ];

    private static readonly HashSet<string> QueryStatusPublicApi = [];

    private static readonly HashSet<string> SnowflakeDbCommandPublicApi =
    [

        "C:()",
        $"C:({nameof(SnowflakeDbConnection)})",
        $"C:({nameof(SnowflakeDbConnection)}, {nameof(String)})",
        $"P:get_{nameof(DbCommand.CommandText)}()",
        $"P:set_{nameof(DbCommand.CommandText)}({nameof(String)})",
        $"P:get_{nameof(DbCommand.CommandTimeout)}()",
        $"P:set_{nameof(DbCommand.CommandTimeout)}({nameof(Int32)})",
        $"P:get_{nameof(DbCommand.CommandType)}()",
        $"P:set_{nameof(DbCommand.CommandType)}({nameof(CommandType)})",
        $"P:get_{nameof(DbCommand.DesignTimeVisible)}()",
        $"P:set_{nameof(DbCommand.DesignTimeVisible)}({nameof(Boolean)})",
        $"P:get_{nameof(DbCommand.UpdatedRowSource)}()",
        $"P:set_{nameof(DbCommand.UpdatedRowSource)}({nameof(UpdateRowSource)})",
        $"P:get_{nameof(SnowflakeDbCommand.QueryTag)}()",
        $"P:set_{nameof(SnowflakeDbCommand.QueryTag)}(String)",
        $"M:{nameof(SnowflakeDbCommand.ExecuteNonQueryAsync)}(CancellationToken)",
        $"M:{nameof(SnowflakeDbCommand.ExecuteScalarAsync)}(CancellationToken)",
        $"M:{nameof(SnowflakeDbCommand.ExecuteDbDataReaderWithMemoryStream)}(MemoryStream)",
        $"M:{nameof(SnowflakeDbCommand.ExecuteInAsyncMode)}()",
        $"M:{nameof(SnowflakeDbCommand.ExecuteAsyncInAsyncMode)}(CancellationToken)",
        $"M:{nameof(SnowflakeDbCommand.GetQueryStatus)}(String)",
        $"M:{nameof(SnowflakeDbCommand.GetQueryStatusAsync)}(String, CancellationToken)",
        $"M:{nameof(SnowflakeDbCommand.GetResultsFromQueryId)}(String)",
        $"M:{nameof(SnowflakeDbCommand.GetResultsFromQueryIdAsync)}(String, CancellationToken)",
        $"M:{nameof(SnowflakeDbCommand.GetQueryId)}()",
        $"M:{nameof(SnowflakeDbCommand.Cancel)}()",
        $"M:{nameof(DbCommand.ExecuteNonQuery)}()",
        $"M:{nameof(DbCommand.ExecuteScalar)}()",
        $"M:{nameof(DbCommand.Prepare)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbDataReaderPublicApi =
    [
        $"P:get_{nameof(DbDataReader.FieldCount)}()",
        $"P:get_{nameof(DbDataReader.RecordsAffected)}()",
        $"P:get_{nameof(DbDataReader.HasRows)}()",
        $"P:get_{nameof(DbDataReader.IsClosed)}()",
        $"P:get_{nameof(DbDataReader.Depth)}()",
        $"P:get_Item({nameof(Int32)})",
        $"P:get_Item({nameof(String)})",
        $"M:{nameof(DbDataReader.Read)}()",
        $"M:{nameof(DbDataReader.IsDBNull)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetValue)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetValues)}({nameof(Object)}[])",
        $"M:{nameof(DbDataReader.GetInt64)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetInt32)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetInt16)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetDecimal)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetBoolean)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetByte)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetBytes)}({nameof(Int32)}, {nameof(Int64)}, {nameof(Byte)}[], {nameof(Int32)}, {nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetChar)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetChars)}({nameof(Int32)}, {nameof(Int64)}, {nameof(Char)}[], {nameof(Int32)}, {nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetDataTypeName)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetDateTime)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetDouble)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetFieldType)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetFloat)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetGuid)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetName)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.GetOrdinal)}({nameof(String)})",
        $"M:{nameof(DbDataReader.GetString)}({nameof(Int32)})",
        $"M:{nameof(DbDataReader.NextResult)}()",
        $"M:{nameof(DbDataReader.NextResultAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(DbDataReader.GetEnumerator)}()",
        $"M:{nameof(DbDataReader.Close)}()",
        $"M:{nameof(DbDataReader.ReadAsync)}({nameof(CancellationToken)})",
        $"M:{nameof(DbDataReader.GetSchemaTable)}()",
        $"M:{nameof(SnowflakeDbDataReader.GetQueryId)}()",
        $"M:{nameof(SnowflakeDbDataReader.GetTimeSpan)}({nameof(Int32)})",
        $"M:{nameof(SnowflakeDbDataReader.GetObject)}({nameof(Int32)})",
        $"M:{nameof(SnowflakeDbDataReader.GetArray)}({nameof(Int32)})",
        $"M:{nameof(SnowflakeDbDataReader.GetMap)}({nameof(Int32)})",
    ];

    private static readonly HashSet<string> SnowflakeDbParameterPublicApi =
    [
        "C:()",
        $"C:({nameof(String)}, {nameof(SFDataType)})",
        $"C:({nameof(Int32)}, {nameof(SFDataType)})",
        $"P:get_{nameof(SnowflakeDbParameter.SFDataType)}()",
        $"P:set_{nameof(SnowflakeDbParameter.SFDataType)}({nameof(SFDataType)})",
        $"P:get_{nameof(DbParameter.DbType)}()",
        $"P:set_{nameof(DbParameter.DbType)}({nameof(DbType)})",
        $"P:get_{nameof(DbParameter.Direction)}()",
        $"P:set_{nameof(DbParameter.Direction)}({nameof(ParameterDirection)})",
        $"P:get_{nameof(DbParameter.IsNullable)}()",
        $"P:set_{nameof(DbParameter.IsNullable)}({nameof(Boolean)})",
        $"P:get_{nameof(DbParameter.ParameterName)}()",
        $"P:set_{nameof(DbParameter.ParameterName)}({nameof(String)})",
        $"P:get_{nameof(DbParameter.Size)}()",
        $"P:set_{nameof(DbParameter.Size)}({nameof(Int32)})",
        $"P:get_{nameof(DbParameter.SourceColumn)}()",
        $"P:set_{nameof(DbParameter.SourceColumn)}({nameof(String)})",
        $"P:get_{nameof(DbParameter.SourceColumnNullMapping)}()",
        $"P:set_{nameof(DbParameter.SourceColumnNullMapping)}({nameof(Boolean)})",
        $"P:get_{nameof(DbParameter.Value)}()",
        $"P:set_{nameof(DbParameter.Value)}({nameof(Object)})",
        $"M:{nameof(DbParameter.ResetDbType)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbParameterCollectionPublicApi =
    [
        "C:()",
        $"P:get_{nameof(DbParameterCollection.Count)}()",
        $"P:get_{nameof(DbParameterCollection.SyncRoot)}()",
        $"M:{nameof(DbParameterCollection.Add)}({nameof(Object)})",
        $"M:{nameof(SnowflakeDbParameterCollection.Add)}({nameof(String)}, {nameof(SFDataType)})",
        $"M:{nameof(DbParameterCollection.AddRange)}({nameof(Array)})",
        $"M:{nameof(DbParameterCollection.Clear)}()",
        $"M:{nameof(DbParameterCollection.Contains)}({nameof(Object)})",
        $"M:{nameof(DbParameterCollection.Contains)}({nameof(String)})",
        $"M:{nameof(DbParameterCollection.CopyTo)}({nameof(Array)}, {nameof(Int32)})",
        $"M:{nameof(DbParameterCollection.GetEnumerator)}()",
        $"M:{nameof(DbParameterCollection.IndexOf)}({nameof(Object)})",
        $"M:{nameof(DbParameterCollection.IndexOf)}({nameof(String)})",
        $"M:{nameof(DbParameterCollection.Insert)}({nameof(Int32)}, {nameof(Object)})",
        $"M:{nameof(DbParameterCollection.Remove)}({nameof(Object)})",
        $"M:{nameof(DbParameterCollection.RemoveAt)}({nameof(Int32)})",
        $"M:{nameof(DbParameterCollection.RemoveAt)}({nameof(String)})",
    ];

    private static readonly HashSet<string> SnowflakeDbTransactionPublicApi =
    [
        $"P:get_{nameof(DbTransaction.IsolationLevel)}()",
        $"M:{nameof(DbTransaction.Commit)}()",
        $"M:{nameof(DbTransaction.Rollback)}()",
        .. TransactionAsyncPublicApi.Members,
    ];

    private static readonly HashSet<string> SnowflakeActivityStarterPublicApi =
    [
        $"M:{nameof(SnowflakeActivityStarter.StartActivity)}({nameof(SnowflakeDbCommand)}, {nameof(String)})",
        $"M:{nameof(SnowflakeActivityStarter.SetSuccess)}({nameof(Activity)})",
        $"M:{nameof(SnowflakeActivityStarter.SetException)}({nameof(Activity)}, {nameof(Exception)})",
        $"M:{nameof(SnowflakeActivityStarter.AddTelemetryEvent)}({nameof(Activity)}, {nameof(String)})",
        $"M:{nameof(SnowflakeActivityStarter.AddTelemetryEvent)}({nameof(Activity)}, {nameof(String)}, {nameof(ActivityTagsCollection)})",
    ];

    private static readonly HashSet<string> SessionTelemetryModuleFacadePublicApi =
    [
        $"M:{nameof(SessionTelemetryModuleFacade.SetFlushSize)}({nameof(Int32)})",
        $"M:{nameof(SessionTelemetryModuleFacade.SetFlushInterval)}({nameof(Int32)})",
    ];

    private static readonly HashSet<string> ChangedSessionBehaviorPublicApi = [];

    private static readonly HashSet<string> SnowflakeCredentialManagerPublicApi =
    [
        $"M:{nameof(ISnowflakeCredentialManager.GetCredentials)}({nameof(String)})",
        $"M:{nameof(ISnowflakeCredentialManager.RemoveCredentials)}({nameof(String)})",
        $"M:{nameof(ISnowflakeCredentialManager.SaveCredentials)}({nameof(String)}, {nameof(String)})",
    ];

    private static readonly HashSet<string> SnowflakeCredentialManagerFactoryPublicApi =
    [
        "C:()",
        $"M:{nameof(SnowflakeCredentialManagerFactory.UseDefaultCredentialManager)}()",
        $"M:{nameof(SnowflakeCredentialManagerFactory.UseInMemoryCredentialManager)}()",
        $"M:{nameof(SnowflakeCredentialManagerFactory.UseFileCredentialManager)}()",
        $"M:{nameof(SnowflakeCredentialManagerFactory.UseWindowsCredentialManager)}()",
        $"M:{nameof(SnowflakeCredentialManagerFactory.SetCredentialManager)}({nameof(ISnowflakeCredentialManager)})",
        $"M:{nameof(SnowflakeCredentialManagerFactory.GetCredentialManager)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbCommandBuilderPublicApi =
    [
        "C:()",
        $"C:({nameof(SnowflakeDbDataAdapter)})",
        $"P:get_{nameof(DbCommandBuilder.QuotePrefix)}()",
        $"P:set_{nameof(DbCommandBuilder.QuotePrefix)}({nameof(String)})",
        $"P:get_{nameof(DbCommandBuilder.QuoteSuffix)}()",
        $"P:set_{nameof(DbCommandBuilder.QuoteSuffix)}({nameof(String)})",
    ];

    private static readonly HashSet<string> SnowflakeDbDataAdapterPublicApi =
    [
        "C:()",
        $"C:({nameof(SnowflakeDbCommand)})",
        $"C:({nameof(String)}, {nameof(SnowflakeDbConnection)})",
        $"P:get_SelectCommand()",
        $"P:set_SelectCommand({nameof(SnowflakeDbCommand)})",
    ];

    private static readonly HashSet<string> SnowflakeDbFactoryPublicApi =
    [
        "C:()",
        $"M:{nameof(DbProviderFactory.CreateCommand)}()",
        $"M:{nameof(DbProviderFactory.CreateConnection)}()",
        $"M:{nameof(DbProviderFactory.CreateParameter)}()",
        $"M:{nameof(DbProviderFactory.CreateConnectionStringBuilder)}()",
        $"M:{nameof(DbProviderFactory.CreateCommandBuilder)}()",
        $"M:{nameof(DbProviderFactory.CreateDataAdapter)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbLoggerConfigPublicApi =
    [
        "C:()",
        $"M:{nameof(SnowflakeDbLoggerConfig.ResetCustomLogger)}()",
        $"M:{nameof(SnowflakeDbLoggerConfig.SetCustomLogger)}({nameof(ILogger)})",
    ];

    private static readonly HashSet<string> SnowflakeDbConnectionPoolPublicApi =
    [
        $"M:{nameof(SnowflakeDbConnectionPool.ClearAllPools)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.SetMaxPoolSize)}({nameof(Int32)})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetMaxPoolSize)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.SetTimeout)}({nameof(Int64)})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetTimeout)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.GetCurrentPoolSize)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.SetPooling)}({nameof(Boolean)})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPooling)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPooling)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetMinPoolSize)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetMaxPoolSize)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetCurrentPoolSize)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetExpirationTimeout)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetConnectionTimeout)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetWaitForIdleSessionTimeout)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.ClearPool)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetChangedSession)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPool)}({nameof(String)})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPool)}({PoolKeyParams})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPoolPartition)}({nameof(String)})",
        $"M:{nameof(SnowflakeDbConnectionPool.GetPoolPartition)}({PoolKeyParams})",
        $"P:get_{nameof(SnowflakeDbConnectionPool.MaxPoolSize)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.MinPoolSize)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.CurrentPoolSize)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.PoolingEnabled)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.ExpirationTimeout)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.ConnectionTimeout)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.WaitingForIdleSessionTimeout)}()",
        $"P:get_{nameof(SnowflakeDbConnectionPool.ChangedSession)}()",
        $"M:{nameof(SnowflakeDbConnectionPool.Clear)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbSessionPoolPublicApi =
    [
        $"M:{nameof(SnowflakeDbSessionPool.GetPooling)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetMinPoolSize)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetMaxPoolSize)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetCurrentPoolSize)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetExpirationTimeout)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetConnectionTimeout)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetWaitForIdleSessionTimeout)}()",
        $"M:{nameof(SnowflakeDbSessionPool.ClearPool)}()",
        $"M:{nameof(SnowflakeDbSessionPool.GetChangedSession)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbDriverPublicApi =
    [
        "C:()",
        $"M:{nameof(SnowflakeDbDriver.GetFipsStatus)}()",
    ];

    private static readonly HashSet<string> SnowflakeFipsStatusPublicApi =
    [
        "C:()",
        $"P:get_{nameof(SnowflakeFipsStatus.IsFips)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbExceptionPublicApi =
    [
        "P:get_SqlState()",
        "P:get_QueryId()",
        "P:set_QueryId(String)",
        "P:get_ErrorCode()",
        "C:(String, Int32, String, String)",
        "C:(SFError, String, Exception)",
        "C:(SFError, Object[])",
        "C:(String, SFError, Object[])",
        "C:(Exception, SFError, Object[])",
        "C:(Exception, String, SFError, Object[])",
        "P:get_IsTransient()",
    ];

    private static readonly HashSet<string> SnowflakeConnectionExceptionPublicApi =
    [
        $"P:get_{nameof(SnowflakeConnectionException.RequiresReauthentication)}()",
    ];

    private static readonly HashSet<string> SnowflakeDbExceptionSubclassPublicApi = [];

    private static readonly Dictionary<Type, HashSet<string>> PublicApiSurface = new()
    {
        [typeof(SnowflakeDbConnection)] = SnowflakeDbConnectionPublicApi,
        [typeof(SnowflakeDbConnectionStringBuilder)] = SnowflakeDbConnectionStringBuilderPublicApi,
        [typeof(ISnowflakeDbConnection)] = ISnowflakeDbConnectionPublicApi,
        [typeof(QueryStatus)] = QueryStatusPublicApi,
        [typeof(SnowflakeDbCommand)] = SnowflakeDbCommandPublicApi,
        [typeof(SnowflakeDbCommandBuilder)] = SnowflakeDbCommandBuilderPublicApi,
        [typeof(SnowflakeDbDataAdapter)] = SnowflakeDbDataAdapterPublicApi,
        [typeof(SnowflakeDbDataReader)] = SnowflakeDbDataReaderPublicApi,
        [typeof(SnowflakeDbFactory)] = SnowflakeDbFactoryPublicApi,
        [typeof(SnowflakeDbLoggerConfig)] = SnowflakeDbLoggerConfigPublicApi,
        [typeof(SnowflakeDbParameter)] = SnowflakeDbParameterPublicApi,
        [typeof(SnowflakeDbParameterCollection)] = SnowflakeDbParameterCollectionPublicApi,
        [typeof(SnowflakeDbConnectionPool)] = SnowflakeDbConnectionPoolPublicApi,
        [typeof(SnowflakeDbSessionPool)] = SnowflakeDbSessionPoolPublicApi,
        [typeof(SnowflakeDbTransaction)] = SnowflakeDbTransactionPublicApi,
        [typeof(SnowflakeActivityStarter)] = SnowflakeActivityStarterPublicApi,
        [typeof(SessionTelemetryModuleFacade)] = SessionTelemetryModuleFacadePublicApi,
        [typeof(ChangedSessionBehavior)] = ChangedSessionBehaviorPublicApi,
        [typeof(ISnowflakeCredentialManager)] = SnowflakeCredentialManagerPublicApi,
        [typeof(SnowflakeCredentialManagerFactory)] = SnowflakeCredentialManagerFactoryPublicApi,
        [typeof(SnowflakeDbDriver)] = SnowflakeDbDriverPublicApi,
        [typeof(SnowflakeFipsStatus)] = SnowflakeFipsStatusPublicApi,
        [typeof(SnowflakeDbException)] = SnowflakeDbExceptionPublicApi,
        [typeof(SnowflakeConnectionException)] = SnowflakeConnectionExceptionPublicApi,
        [typeof(SnowflakeAuthenticationException)] = SnowflakeDbExceptionSubclassPublicApi,
        [typeof(SnowflakeConfigurationException)] = SnowflakeDbExceptionSubclassPublicApi,
        [typeof(SnowflakeQueryException)] = SnowflakeDbExceptionSubclassPublicApi,
        [typeof(SnowflakeFileTransferException)] = SnowflakeDbExceptionSubclassPublicApi,
        [typeof(SnowflakeDataConversionException)] = SnowflakeDbExceptionSubclassPublicApi,
        [typeof(SnowflakeNotSupportedException)] = SnowflakeDbExceptionSubclassPublicApi,
    };

    public static IEnumerable<object[]> PublicAreSurfaceKeys => PublicApiSurface.Keys.Select(x => new object[] { x });

    [SnowflakeFact]
    public void TestPublicTypesAllowList_NoPublicTypesOutsideAllowList()
    {
        var allowedPublicTypes = new HashSet<string>
        {
            typeof(SnowflakeDbConnection).FullName!,
            typeof(SnowflakeDbConnectionStringBuilder).FullName!,
            typeof(SnowflakeDbCommand).FullName!,
            typeof(SnowflakeDbCommandBuilder).FullName!,
            typeof(SnowflakeDbDataAdapter).FullName!,
            typeof(SnowflakeDbDataReader).FullName!,
            typeof(SnowflakeDbFactory).FullName!,
            typeof(SnowflakeDbLoggerConfig).FullName!,
            typeof(SnowflakeDbParameter).FullName!,
            typeof(SnowflakeDbParameterCollection).FullName!,
            typeof(SnowflakeDbConnectionPool).FullName!,
            typeof(SnowflakeDbSessionPool).FullName!,
            typeof(SnowflakeDbTransaction).FullName!,
            typeof(SnowflakeActivityStarter).FullName!,
            typeof(SessionTelemetryModuleFacade).FullName!,
            typeof(ChangedSessionBehavior).FullName!,
            typeof(ISnowflakeCredentialManager).FullName!,
            typeof(SnowflakeCredentialManagerFactory).FullName!,
            typeof(SnowflakeDbDriver).FullName!,
            typeof(SnowflakeFipsStatus).FullName!,
            typeof(SnowflakeDbException).FullName!,
            typeof(SnowflakeConnectionException).FullName!,
            typeof(SnowflakeAuthenticationException).FullName!,
            typeof(SnowflakeConfigurationException).FullName!,
            typeof(SnowflakeQueryException).FullName!,
            typeof(SnowflakeFileTransferException).FullName!,
            typeof(SnowflakeDataConversionException).FullName!,
            typeof(SnowflakeNotSupportedException).FullName!,
            typeof(SFError).FullName!,
            typeof(SFDataType).FullName!,
            typeof(ISnowflakeDbConnection).FullName!,
            typeof(QueryStatus).FullName!,
        };

        var violations = AssemblyUtil.LoadAssembly(AssembliesMetadata.RootAssembly).GetTypes()
            .Where(t => t.IsPublic || t.IsNestedPublic)
            .Select(type => type.FullName ?? type.Name)
            .Where(fullName => !allowedPublicTypes.Contains(fullName))
            .Where(fullName => !fullName.Contains("+<G>"))
            .ToList();

        violations.ShouldBeEmpty(m => $"Public types not in allow-list found {m}");
    }

    [SnowflakeFact]
    public void TestSnowflakeDbConnectionPool_SingleConnectionCacheSwitchIsNotPublic()
    {
        Skip.OnOldDriver("BD#pool-cache-variant-not-ported", "pins the new driver's behavior");
        string[] cacheSwitchMethods =
        [
            "SetOldConnectionPoolVersion",
            "ForceConnectionPoolVersion",
            "GetConnectionPoolVersion",
        ];

        var violations = typeof(SnowflakeDbConnectionPool)
            .GetMethods(BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static)
            .Select(method => method.Name)
            .Where(cacheSwitchMethods.Contains)
            .ToList();

        violations.ShouldBeEmpty("The single-connection cache pool switch is not ported");
    }

    [SnowflakeFact]
    public void TestSnowflakeDbConnectionPool_IsNonStaticClassWithNoPublicConstructor()
    {
        Skip.OnOldDriver("BD#pool-public-constructor-removed", "pins the new driver's behavior");
        var type = typeof(SnowflakeDbConnectionPool);

        Assert.True(type.IsClass);
        Assert.False(type.IsAbstract);
        Assert.False(type.IsSealed);
        Assert.Empty(type.GetConstructors());
        Assert.NotNull(type.GetConstructor(
            BindingFlags.Instance | BindingFlags.NonPublic,
            null,
            [typeof(PoolKey), typeof(ConnectionPoolConfig), typeof(ISessionSource)],
            null));
    }

    [SnowflakeFact]
    public void TestGetPoolAndSnowflakeDbSessionPool_AreObsoleteWarnings()
    {
        Skip.OnOldDriver("BD#pool-get-pool-obsolete", "pins the new driver's behavior");
        const string message =
            "Use GetPoolPartition and its properties. SnowflakeDbSessionPool will be removed in the next major version.";

        AssertObsoleteWarning(typeof(SnowflakeDbSessionPool), message);
        AssertObsoleteWarning(PoolMethod(nameof(SnowflakeDbConnectionPool.GetPool), typeof(string)), message);
        AssertObsoleteWarning(
            PoolMethod(
                nameof(SnowflakeDbConnectionPool.GetPool),
                typeof(string),
                typeof(SecureString),
                typeof(SecureString),
                typeof(SecureString)),
            message);
    }

    [SnowflakeFact]
    public void TestGetPoolPartition_IsNotObsolete()
    {
        Assert.Null(PoolMethod(nameof(SnowflakeDbConnectionPool.GetPoolPartition), typeof(string))
            .GetCustomAttribute<ObsoleteAttribute>());
        Assert.Null(PoolMethod(
                nameof(SnowflakeDbConnectionPool.GetPoolPartition),
                typeof(string),
                typeof(SecureString),
                typeof(SecureString),
                typeof(SecureString))
            .GetCustomAttribute<ObsoleteAttribute>());
    }

    [SnowflakeTheory]
    [MemberData(nameof(PublicAreSurfaceKeys))]
    public void TestPublicApiSurface_PublicMembersMustNotGrowBeyondAllowList(Type type)
    {
        var allowedMembers = PublicApiSurface[type];
        var members = type.GetMembers(BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly);

        var violations = members
            .Select(FormatMemberSignature)
            .OfType<string>()
            .Where(signature => !allowedMembers.Contains(signature))
            .Select(signature => $"{type.Name}.{signature}").ToList();

        violations.ShouldBeEmpty(m => $"New public members found on {type.Name} not in allow-list: {m}");
    }

    [SnowflakeFact]
    public void TestNoProtoTypesInPublicApi_ProtoTypesMustNotLeakThroughPublicSurface()
    {
        var violations = new List<string>();

        var publicTypes = AssemblyUtil
            .LoadAssembly(AssembliesMetadata.RootAssembly)
            .GetTypes()
            .Where(t => t.IsPublic || t.IsNestedPublic);

        foreach (var type in publicTypes)
        {
            var members = type.GetMembers(BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly);

            foreach (var member in members)
            {
                var referencedTypes = GetReferencedTypes(member);
                violations.AddRange(referencedTypes
                    .Where(refType => refType.Namespace?.StartsWith(AssembliesMetadata.ProtoAssembly.Name, StringComparison.Ordinal) == true)
                    .Select(refType => $"{type.Name}.{member.Name} references {refType.FullName}"));
            }
        }

        violations.ShouldBeEmpty(m => $"Proto types must not appear in public API signatures: {m}");
    }

    private static string? FormatMemberSignature(MemberInfo member)
    {
        return member switch
        {
            ConstructorInfo ctor => $"C:({FormatParams(ctor.GetParameters())})",
            MethodInfo { IsSpecialName: true } method when method.Name.StartsWith("get_") =>
                $"P:{method.Name}({FormatParams(method.GetParameters())})",
            MethodInfo { IsSpecialName: true } method when method.Name.StartsWith("set_") =>
                $"P:{method.Name}({FormatParams(method.GetParameters())})",
            MethodInfo { IsSpecialName: false } method =>
                $"M:{method.Name}({FormatParams(method.GetParameters())})",
            _ => null,
        };
    }

    private static string FormatParams(ParameterInfo[] parameters) =>
        string.Join(", ", parameters.Select(p => FormatTypeName(p.ParameterType)));

    private static string FormatTypeName(Type type)
    {
        if (type.IsArray)
            return $"{FormatTypeName(type.GetElementType()!)}[]";

        if (!type.IsGenericType)
            return type.Name;

        var name = type.Name.Split('`')[0];
        var args = string.Join(", ", type.GetGenericArguments().Select(FormatTypeName));
        return $"{name}<{args}>";
    }

    private static void AssertObsoleteWarning(MemberInfo member, string message)
    {
        var obsolete = member.GetCustomAttribute<ObsoleteAttribute>();
        Assert.NotNull(obsolete);
        Assert.False(obsolete.IsError);
        Assert.Equal(message, obsolete.Message);
    }

    private static MethodInfo PoolMethod(string name, params Type[] types)
    {
        var method = typeof(SnowflakeDbConnectionPool).GetMethod(name, types);
        Assert.NotNull(method);
        return method;
    }

    private static IEnumerable<Type> GetReferencedTypes(MemberInfo member)
    {
        switch (member)
        {
            case MethodInfo method:
                yield return method.ReturnType;
                foreach (var param in method.GetParameters())
                    yield return param.ParameterType;
                break;

            case PropertyInfo property:
                yield return property.PropertyType;
                break;

            case FieldInfo field:
                yield return field.FieldType;
                break;

            case ConstructorInfo ctor:
                foreach (var param in ctor.GetParameters())
                    yield return param.ParameterType;
                break;
        }
    }
}
#pragma warning restore CS0618
