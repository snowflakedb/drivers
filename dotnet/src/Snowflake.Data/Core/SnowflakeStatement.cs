using System.Buffers;
using System.Data.Common;
using System.Diagnostics;
using System.Globalization;
using Google.Protobuf;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Core.Extensions;
using Snowflake.Data.Core.Handles;
using Snowflake.Data.Core.ResultSet;
using Snowflake.Data.Core.Session;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Interop;
using Snowflake.Data.Interop.Extensions;
using Snowflake.Data.Interop.Handles;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;
using Snowflake.Data.Proto.Errors;
using Snowflake.Data.Telemetry;
using TimeZoneConverter;

namespace Snowflake.Data.Core;

/// <summary>
/// Runs the operations of one <see cref="SnowflakeDbCommand"/> against sf_core.
/// </summary>
/// <remarks>
/// Every execution creates its own sf_core statement handle and releases it as soon as the
/// execution returns, and a reader's result set handle is released once its Arrow C stream is open;
/// an open reader holds only that stream, which the driver owns. All sf_core calls go through the
/// asynchronous FFI so that <see cref="Cancel"/> and command timeouts can interrupt them; the
/// synchronous methods block on that path through <see cref="SyncOverAsync"/>.
/// </remarks>
internal sealed class SnowflakeStatement : ISnowflakeStatement
{
    private const int UploadChunkSize = 8 * 1024 * 1024;
    private const int QueryCanceledSqlState = 57014;
    private const int QueryCanceledVendorCode = 604;
    private const string QueryCanceledMessage = "SQL execution canceled";
    private const string StageBindingThresholdParameter = "CLIENT_STAGE_ARRAY_BINDING_THRESHOLD";
    private const string TimeZoneParameter = "TIMEZONE";
    private const long DefaultStageBindingThreshold = 65280;

    private static readonly TimeSpan UploadAbortTimeout = TimeSpan.FromSeconds(10);

    private readonly IConnectionHandleWrapper _connection;
    private readonly IResultSetInterpreter _resultSetInterpreter;
    private readonly IQueryStatusPoller _queryStatusPoller;
    private readonly IDatabaseDriverService _driverService;
    private readonly IResultSetReaderFactory _resultSetReaderFactory;
    private readonly ILogger<SnowflakeStatement> _logger;
    private readonly LockObject _lock = new();

    private OperationScope? _inFlight;
    private volatile string? _lastQueryId;

    internal SnowflakeStatement(
        IConnectionHandleWrapper connection,
        IResultSetInterpreter resultSetInterpreter,
        IQueryStatusPoller queryStatusPoller,
        IDatabaseDriverService driverService,
        IResultSetReaderFactory resultSetReaderFactory,
        ILogger<SnowflakeStatement> logger)
    {
        _connection = connection;
        _resultSetInterpreter = resultSetInterpreter;
        _queryStatusPoller = queryStatusPoller;
        _driverService = driverService;
        _resultSetReaderFactory = resultSetReaderFactory;
        _logger = logger;
    }

    internal SnowflakeStatement(SnowflakeDbConnection connection)
        : this(connection, ResultSetInterpreter.Instance,
            new QueryStatusPoller(new DatabaseDriverServiceClient(SfCoreTransport.Instance), QueryResultsRetryConfig.GetDefault),
            new DatabaseDriverServiceClient(SfCoreTransport.Instance),
            ResultSetReaderFactory.Instance,
            LoggerProvider.GetLogger<SnowflakeStatement>())
    {
    }

    public string? LastQueryId => _lastQueryId;

    public void Cancel()
    {
        OperationScope? inFlight;
        lock (_lock)
            inFlight = _inFlight;

        // Outside the lock: cancellation runs the continuations of the cancelled operation inline.
        inFlight?.RequestCancel();
    }

    /// <summary>Cancels the operation in flight; the statement stays usable - backward compatibility.</summary>
    public void Dispose() => Cancel();

    public int ExecuteNonQuery(SnowflakeStatementCtx ctx, Activity? activity)
    {
        using var scope = Register(OperationScope.Sync(ctx.CommandTimeout));
        return SyncOverAsync.Wait(ExecuteNonQueryCoreAsync(ctx, activity, scope, scope.Token));
    }

    public async Task<int> ExecuteNonQueryAsync(SnowflakeStatementCtx ctx, Activity? activity, CancellationToken cancellationToken)
    {
        using var scope = Register(OperationScope.Async(ctx.CommandTimeout, cancellationToken));
        return await ExecuteNonQueryCoreAsync(ctx, activity, scope, scope.Token).ConfigureAwait(false);
    }

    public DbDataReader ExecuteReader(SnowflakeStatementCtx ctx)
    {
        using var scope = Register(OperationScope.Sync(ctx.CommandTimeout));
        return SyncOverAsync.Wait(ExecuteReaderCoreAsync(ctx, scope, scope.Token));
    }

    public async Task<DbDataReader> ExecuteReaderAsync(SnowflakeStatementCtx ctx, CancellationToken cancellationToken)
    {
        using var scope = Register(OperationScope.Async(ctx.CommandTimeout, cancellationToken));
        return await ExecuteReaderCoreAsync(ctx, scope, scope.Token).ConfigureAwait(false);
    }

    public DbDataReader ExecutePutFromStream(SnowflakeStatementCtx ctx, MemoryStream stream)
    {
        if (!ctx.Bindings.IsEmpty)
            throw new SnowflakeDriverException(SFError.PUT_FROM_MEMORY_BINDINGS_NOT_SUPPORTED, null);

        using var scope = Register(OperationScope.Sync(ctx.CommandTimeout));
        return SyncOverAsync.Wait(ExecutePutFromStreamCoreAsync(ctx, stream, scope, scope.Token));
    }

    public string ExecuteInAsyncMode(SnowflakeStatementCtx ctx)
    {
        using var scope = Register(OperationScope.Sync(ctx.CommandTimeout));
        return SyncOverAsync.Wait(ExecuteInAsyncModeCoreAsync(ctx, scope, scope.Token));
    }

    public async Task<string> ExecuteInAsyncModeAsync(SnowflakeStatementCtx ctx, CancellationToken cancellationToken)
    {
        using var scope = Register(OperationScope.Async(ctx.CommandTimeout, cancellationToken));
        return await ExecuteInAsyncModeCoreAsync(ctx, scope, scope.Token).ConfigureAwait(false);
    }

    public QueryStatus GetQueryStatus(QueryId queryId)
    {
        // A status lookup does not register: it does not occupy the in-flight slot and Cancel() does not reach it.
        using var scope = OperationScope.Sync(null);
        return SyncOverAsync.Wait(GetQueryStatusCoreAsync(queryId, scope, scope.Token));
    }

    public async Task<QueryStatus> GetQueryStatusAsync(QueryId queryId, CancellationToken cancellationToken)
    {
        // A status lookup does not register: it does not occupy the in-flight slot and Cancel() does not reach it.
        using var scope = OperationScope.Async(null, cancellationToken);
        return await GetQueryStatusCoreAsync(queryId, scope, scope.Token).ConfigureAwait(false);
    }

    public DbDataReader GetResultsFromQueryId(QueryId queryId, TimeSpan? timeout)
    {
        using var scope = Register(OperationScope.Sync(timeout));
        return SyncOverAsync.Wait(GetResultsFromQueryIdCoreAsync(queryId, scope, scope.Token));
    }

    public async Task<DbDataReader> GetResultsFromQueryIdAsync(QueryId queryId, TimeSpan? timeout, CancellationToken cancellationToken)
    {
        using var scope = Register(OperationScope.Async(timeout, cancellationToken));
        return await GetResultsFromQueryIdCoreAsync(queryId, scope, scope.Token).ConfigureAwait(false);
    }

    private async Task<int> ExecuteNonQueryCoreAsync(SnowflakeStatementCtx ctx, Activity? activity, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            using var statement = await CreateNativeStatementAsync(ctx, asyncExecution: false, cancellationToken).ConfigureAwait(false);
            var response = await ExecuteQueryAsync(statement, ctx.Bindings, cancellationToken).ConfigureAwait(false);
            switch (response.ResultCase)
            {
                case ExecuteQueryResponse.ResultOneofCase.Single:
                    return CountSingleResult(response.Single, activity);
                case ExecuteQueryResponse.ResultOneofCase.Multi:
                    return await CountMultiResultAsync(response.Multi, activity, scope, cancellationToken).ConfigureAwait(false);
                default:
                    throw UnexpectedResult(response);
            }
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            throw MapUniversalCoreException(ex, scope);
        }
    }

    private string ReleaseSingleResult(ResultSetResponse resultSet)
    {
        using var resultSetHandle = new NativeResultSetHandle(_driverService, resultSet.ResultSetHandle, _logger);
        SetLastQueryId(resultSet.ResultDescriptor.QueryId);
        return resultSet.ResultDescriptor.QueryId;
    }

    private int CountSingleResult(ResultSetResponse resultSet, Activity? activity)
    {
        using var resultSetHandle = new NativeResultSetHandle(_driverService, resultSet.ResultSetHandle, _logger);

        var descriptor = resultSet.ResultDescriptor;
        SetLastQueryId(descriptor.QueryId);
        var count = _resultSetInterpreter.CalculateUpdateCount(descriptor);
        if (count < 0)
        {
            // exceeded max int, return -1
            activity?.AddTelemetryEvent(TelemetryEvents.RowCountNegative);
        }

        return count;
    }

    private async Task<int> CountMultiResultAsync(MultiStatementResult multi, Activity? activity, OperationScope scope, CancellationToken cancellationToken)
    {
        SetLastQueryId(multi.Parent.QueryId);
        long total = 0;
        foreach (var childQueryId in multi.QueryIds)
        {
            ResultSetResponse child;
            try
            {
                child = await GetChildResultSetAsync(childQueryId, cancellationToken).ConfigureAwait(false);
            }
            catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
            {
                var toThrow = MapUniversalCoreException(ex, scope, mapLastQuery: false);
                toThrow.QueryId ??= childQueryId;
                throw toThrow;
            }

            using var childHandle = new NativeResultSetHandle(_driverService, child.ResultSetHandle, _logger);
            var count = _resultSetInterpreter.CalculateUpdateCount(child.ResultDescriptor);
            if (count < 0)
            {
                activity?.AddTelemetryEvent(TelemetryEvents.RowCountNegative);
                return -1;
            }

            total += count;
            if (total > int.MaxValue)
            {
                activity?.AddTelemetryEvent(TelemetryEvents.RowCountOverflow);
                return -1;
            }
        }

        return (int)total;
    }

    private async Task<DbDataReader> ExecuteReaderCoreAsync(SnowflakeStatementCtx ctx, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            using var statement = await CreateNativeStatementAsync(ctx, asyncExecution: false, cancellationToken).ConfigureAwait(false);
            if (ctx.DescribeOnly)
                return await DescribeAsync(statement, ctx.Bindings, cancellationToken).ConfigureAwait(false);

            var response = await ExecuteQueryAsync(statement, ctx.Bindings, cancellationToken).ConfigureAwait(false);
            return await OpenReaderAsync(response, scope, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            throw MapUniversalCoreException(ex, scope);
        }
    }

    private async Task<DbDataReader> ExecutePutFromStreamCoreAsync(SnowflakeStatementCtx ctx, MemoryStream stream, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            var beginRequest = new ConnectionUploadStreamBeginRequest { ConnHandle = GetConnectionHandle(), Sql = ctx.CommandText };
            if (ctx.QueryTag is not null)
                beginRequest.QueryTag = ctx.QueryTag;
            var begin = await _driverService.ConnectionUploadStreamBeginAsync(beginRequest, cancellationToken).ConfigureAwait(false);

            ConnectionUploadStreamFinishResponse finish;
            try
            {
                await SendUploadChunksAsync(begin.UploadHandle, stream, cancellationToken).ConfigureAwait(false);
                var finishRequest = new ConnectionUploadStreamFinishRequest { UploadHandle = begin.UploadHandle };
                finish = await _driverService.ConnectionUploadStreamFinishAsync(finishRequest, cancellationToken).ConfigureAwait(false);
            }
            catch
            {
                using var abortTimeout = new CancellationTokenSource(UploadAbortTimeout);
                await AbortUploadAsync(begin.UploadHandle, abortTimeout.Token).ConfigureAwait(false);
                throw;
            }

            var resultSet = new ResultSetResponse { ResultSetHandle = finish.ResultSetHandle, ResultDescriptor = finish.ResultDescriptor };
            SetLastQueryId(resultSet.ResultDescriptor.QueryId);
            return await OpenSingleReaderAsync(resultSet, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            throw MapUniversalCoreException(ex, scope);
        }
    }

    private async Task SendUploadChunksAsync(UploadStreamHandle uploadHandle, MemoryStream stream, CancellationToken cancellationToken)
    {
        var remaining = stream.Length - stream.Position;
        var chunkSize = (int)Math.Max(1, Math.Min(remaining, UploadChunkSize));
        var buffer = ArrayPool<byte>.Shared.Rent(chunkSize);
        try
        {
            int read;
            while ((read = await stream.ReadAsync(buffer, 0, chunkSize, cancellationToken).ConfigureAwait(false)) > 0)
            {
                var chunk = new ConnectionUploadStreamChunkRequest { UploadHandle = uploadHandle, Data = ByteString.CopyFrom(buffer, 0, read) };
                await _driverService.ConnectionUploadStreamChunkAsync(chunk, cancellationToken).ConfigureAwait(false);
            }
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(buffer);
        }
    }

    private async Task AbortUploadAsync(UploadStreamHandle uploadHandle, CancellationToken cancellationToken)
    {
        try
        {
            await _driverService.ConnectionUploadStreamAbortAsync(new ConnectionUploadStreamAbortRequest { UploadHandle = uploadHandle }, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex) || ex is OperationCanceledException)
        {
            _logger.LogDebug(ex, "Aborting the upload stream failed; the original error is reported.");
        }
    }

    private async Task<string> ExecuteInAsyncModeCoreAsync(SnowflakeStatementCtx ctx, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            using var statement = await CreateNativeStatementAsync(ctx, asyncExecution: true, cancellationToken).ConfigureAwait(false);
            var response = await ExecuteQueryAsync(statement, ctx.Bindings, cancellationToken).ConfigureAwait(false);
            switch (response.ResultCase)
            {
                case ExecuteQueryResponse.ResultOneofCase.Single:
                    return ReleaseSingleResult(response.Single);
                case ExecuteQueryResponse.ResultOneofCase.Multi:
                    SetLastQueryId(response.Multi.Parent.QueryId);
                    return response.Multi.Parent.QueryId;
                default:
                    throw UnexpectedResult(response);
            }
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            throw MapUniversalCoreException(ex, scope);
        }
    }

    private async Task<QueryStatus> GetQueryStatusCoreAsync(QueryId queryId, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            return await _queryStatusPoller.FetchStatusAsync(GetConnectionHandle(), queryId, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            var toThrow = MapUniversalCoreException(ex, scope, mapLastQuery: false);
            EnrichException(toThrow, queryId);
            throw toThrow;
        }
        catch (SnowflakeException ex)
        {
            EnrichException(ex, queryId);
            throw;
        }
    }

    private async Task<DbDataReader> GetResultsFromQueryIdCoreAsync(QueryId queryId, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            await _queryStatusPoller.WaitUntilFinishedAsync(GetConnectionHandle, queryId, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            var toThrow = MapUniversalCoreException(ex, scope, mapLastQuery: false);
            EnrichException(toThrow, queryId);
            throw toThrow;
        }
        catch (SnowflakeException ex)
        {
            EnrichException(ex, queryId);
            throw;
        }

        try
        {
            var request = new ConnectionGetQueryResultRequest { ConnHandle = GetConnectionHandle(), QueryId = queryId.Value };
            var response = await _driverService.ConnectionGetQueryResultAsync(request, cancellationToken).ConfigureAwait(false);
            return await OpenReaderAsync(response, scope, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            var toThrow = MapUniversalCoreException(ex, scope);
            EnrichException(toThrow, queryId);
            throw toThrow;
        }
        catch (SnowflakeException ex)
        {
            EnrichException(ex, queryId);
            throw;
        }
    }

    /// <summary>
    /// Executes <paramref name="statement"/> with <paramref name="bindings"/> uploaded to the bind stage when they can be
    /// staged and reach <c>CLIENT_STAGE_ARRAY_BINDING_THRESHOLD</c> cells. Otherwise, or when the session time zone of
    /// TIMESTAMP_LTZ bindings cannot be resolved, or when the upload fails with <see cref="ErrorKind.StageBinding"/>,
    /// the bindings are sent with the query.
    /// </summary>
    private async Task<ExecuteQueryResponse> ExecuteQueryAsync(NativeStatementHandle statement, ParameterBindings bindings, CancellationToken cancellationToken)
    {
        if (await ReachesStageBindingThresholdAsync(bindings, cancellationToken).ConfigureAwait(false)
            && await GetStageTimeZoneAsync(bindings, cancellationToken).ConfigureAwait(false) is { } stageTimeZone)
        {
            try
            {
                using var csv = new BindingsBufferHandle(StageBindingsCsvWriter.Write(bindings, stageTimeZone), QueryBindings.BindingTypeOneofCase.Csv);
                var stageRequest = statement.BuildExecuteQueryRequest(csv.ToProto());
                return await _driverService.StatementExecuteQueryAsync(stageRequest, cancellationToken).ConfigureAwait(false);
            }
            catch (ServiceException ex) when (ex.Error.Kind == ErrorKind.StageBinding)
            {
                _logger.LogWarning(ex, "Uploading the bindings to the bind stage failed; sending them with the query instead.");
            }
        }

        using var json = JsonBindings(bindings);
        var request = statement.BuildExecuteQueryRequest(json?.ToProto());
        return await _driverService.StatementExecuteQueryAsync(request, cancellationToken).ConfigureAwait(false);
    }

    private async Task<bool> ReachesStageBindingThresholdAsync(ParameterBindings bindings, CancellationToken cancellationToken)
    {
        if (bindings.StageCellCount == 0)
            return false;

        var threshold = ToStageBindingThreshold(await GetConnectionParameterAsync(StageBindingThresholdParameter, cancellationToken).ConfigureAwait(false));
        return threshold > 0 && bindings.StageCellCount >= threshold;
    }

    /// <summary>
    /// The session time zone TIMESTAMP_LTZ bindings are staged in, UTC when there are none, or null when the session
    /// <c>TIMEZONE</c> cannot be resolved.
    /// </summary>
    private async Task<TimeZoneInfo?> GetStageTimeZoneAsync(ParameterBindings bindings, CancellationToken cancellationToken)
    {
        if (!bindings.HasStageTimestampLtz)
            return TimeZoneInfo.Utc;

        var setting = await GetConnectionParameterAsync(TimeZoneParameter, cancellationToken).ConfigureAwait(false);
        var timeZoneName = setting?.ValueCase == ConfigSetting.ValueOneofCase.StringValue ? setting.StringValue : null;
        if (timeZoneName is not null && TZConvert.TryGetTimeZoneInfo(timeZoneName, out var timeZone))
            return timeZone;

        _logger.LogWarning("The session time zone {TimeZone} cannot be resolved; sending the bindings with the query instead.", timeZoneName);
        return null;
    }

    private async Task<ConfigSetting?> GetConnectionParameterAsync(string key, CancellationToken cancellationToken)
    {
        var request = new ConnectionGetParameterRequest { ConnHandle = GetConnectionHandle(), Key = key };
        var response = await _driverService.ConnectionGetParameterAsync(request, cancellationToken).ConfigureAwait(false);
        return response.TypedValue;
    }

    private static long ToStageBindingThreshold(ConfigSetting? setting) => setting?.ValueCase switch
    {
        ConfigSetting.ValueOneofCase.IntValue => setting.IntValue,
        ConfigSetting.ValueOneofCase.StringValue when long.TryParse(setting.StringValue, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var threshold) => threshold,
        _ => DefaultStageBindingThreshold,
    };

    private static BindingsBufferHandle? JsonBindings(ParameterBindings bindings) =>
        bindings.IsEmpty ? null : new BindingsBufferHandle(ParameterBindingsSerializer.Serialize(bindings), QueryBindings.BindingTypeOneofCase.Json);

    private async Task<DbDataReader> DescribeAsync(NativeStatementHandle statement, ParameterBindings bindings, CancellationToken cancellationToken)
    {
        using var json = JsonBindings(bindings);
        var request = statement.BuildPrepareRequest(json?.ToProto());
        var response = await _driverService.StatementPrepareAsync(request, cancellationToken).ConfigureAwait(false);
        var prepared = response.Result;
        SetLastQueryId(prepared.QueryId);

        var descriptor = new ResultSetDescriptor { QueryId = prepared.QueryId };
        descriptor.Columns.Add(prepared.Columns);

        if (prepared.HasSqlState)
            descriptor.SqlState = prepared.SqlState;

        // The described query's schema comes from its columns; the Arrow stream sf_core also returns is not read.
        prepared.Release();

        return _resultSetReaderFactory.CreateForSchemaOnly(descriptor);
    }

    private async Task<DbDataReader> OpenReaderAsync(ExecuteQueryResponse response, OperationScope scope, CancellationToken cancellationToken)
    {
        switch (response.ResultCase)
        {
            case ExecuteQueryResponse.ResultOneofCase.Single:
                SetLastQueryId(response.Single.ResultDescriptor.QueryId);
                return await OpenSingleReaderAsync(response.Single, cancellationToken).ConfigureAwait(false);
            case ExecuteQueryResponse.ResultOneofCase.Multi:
                SetLastQueryId(response.Multi.Parent.QueryId);
                return await OpenMultiReaderAsync(response.Multi, scope, cancellationToken).ConfigureAwait(false);
            default:
                throw UnexpectedResult(response);
        }
    }

    private async Task<DbDataReader> OpenSingleReaderAsync(ResultSetResponse resultSet, CancellationToken cancellationToken)
    {
        var descriptor = resultSet.ResultDescriptor;
        var batches = await ExportBatchesAsync(resultSet, cancellationToken).ConfigureAwait(false);
        try
        {
            var recordsAffected = _resultSetInterpreter.CalculateRecordsAffected(descriptor);
            var sessionTimeZone = await SessionTimeZoneAsync(descriptor, cancellationToken).ConfigureAwait(false);
            return _resultSetReaderFactory.Create(batches, descriptor, recordsAffected, sessionTimeZone, numberOverflowAsString: _connection.NumberOverflowAsString);
        }
        catch
        {
            batches.Dispose();
            throw;
        }
    }

    private async Task<DbDataReader> OpenMultiReaderAsync(MultiStatementResult multi, OperationScope scope, CancellationToken cancellationToken)
    {
        var initialScope = scope;
        var resultSet = _resultSetReaderFactory.CreateMultiResultSet(
            multi.Parent.QueryId,
            multi.QueryIds,
            (queryId, token) => initialScope is { } activeScope
                ? OpenScopedChildResultSetAsync(queryId, activeScope, token)
                : OpenLaterChildResultSetAsync(queryId, token));
        try
        {
            if (multi.QueryIds.Count > 0)
                await resultSet.NextResultAsync(cancellationToken).ConfigureAwait(false);

            initialScope = null;
            return _resultSetReaderFactory.Create(resultSet);
        }
        catch
        {
            initialScope = null;
            resultSet.Close();
            throw;
        }
    }

    private async Task<ISnowflakeResultSet> OpenScopedChildResultSetAsync(string queryId, OperationScope scope, CancellationToken cancellationToken)
    {
        try
        {
            return await OpenChildResultSetAsync(queryId, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            var toThrow = MapUniversalCoreException(ex, scope, mapLastQuery: false);
            toThrow.QueryId ??= queryId;
            throw toThrow;
        }
    }

    private async Task<ISnowflakeResultSet> OpenLaterChildResultSetAsync(string queryId, CancellationToken cancellationToken)
    {
        try
        {
            return await OpenChildResultSetAsync(queryId, cancellationToken).ConfigureAwait(false);
        }
        catch (Exception ex) when (UniversalCoreExceptions.IsUniversalCoreException(ex))
        {
            var carrier = MapChildException(ex, queryId, cancellationToken);
            carrier.QueryId ??= queryId;
            throw carrier;
        }
    }

    private async Task<ISnowflakeResultSet> OpenChildResultSetAsync(string queryId, CancellationToken cancellationToken)
    {
        var child = await GetChildResultSetAsync(queryId, cancellationToken).ConfigureAwait(false);
        var batches = await ExportBatchesAsync(child, cancellationToken).ConfigureAwait(false);
        try
        {
            var recordsAffected = _resultSetInterpreter.CalculateRecordsAffected(child.ResultDescriptor);
            var sessionTimeZone = await SessionTimeZoneAsync(child.ResultDescriptor, cancellationToken).ConfigureAwait(false);
            return _resultSetReaderFactory.CreateResultSet(batches, child.ResultDescriptor, recordsAffected, sessionTimeZone, numberOverflowAsString: _connection.NumberOverflowAsString);
        }
        catch
        {
            batches.Dispose();
            throw;
        }
    }

    private Task<ResultSetResponse> GetChildResultSetAsync(string queryId, CancellationToken cancellationToken) =>
        _driverService.ConnectionGetResultSetAsync(
            new ConnectionGetResultSetRequest { ConnHandle = GetConnectionHandle(), QueryId = queryId },
            cancellationToken);

    private async Task<IRecordBatchSource> ExportBatchesAsync(ResultSetResponse resultSet, CancellationToken cancellationToken)
    {
        using var resultSetHandle = new NativeResultSetHandle(_driverService, resultSet.ResultSetHandle, _logger);
        var exportRequest = resultSetHandle.BuildGetStreamRequest(out var stream);
        try
        {
            await _driverService.ResultSetExportStreamAsync(exportRequest, cancellationToken).ConfigureAwait(false);
        }
        catch
        {
            stream.Dispose();
            throw;
        }

        return SfCoreRecordBatchSource.Open(_driverService, stream, resultSet.ResultDescriptor.QueryId);
    }

    /// <summary>
    /// The time zone the TIMESTAMP_LTZ columns of <paramref name="descriptor"/> are read in. sf_core is asked for
    /// the session's TIMEZONE only when the connection honors it and the result has a TIMESTAMP_LTZ column.
    /// </summary>
    private async Task<TimeZoneInfo> SessionTimeZoneAsync(ResultSetDescriptor descriptor, CancellationToken cancellationToken)
    {
        if (!_connection.HonorSessionTimezone || !descriptor.Columns.Any(IsTimestampLtz))
            return TimeZoneInfo.Local;

        var request = new ConnectionGetParameterRequest { ConnHandle = GetConnectionHandle(), Key = SessionTimeZone.ParameterName };
        var response = await _driverService.ConnectionGetParameterAsync(request, cancellationToken).ConfigureAwait(false);
        var name = response.TypedValue is { ValueCase: ConfigSetting.ValueOneofCase.StringValue } setting
            ? setting.StringValue
            : null;
        return SessionTimeZone.Resolve(name, _logger);
    }

    private static bool IsTimestampLtz(ColumnMetadata column) =>
        SnowflakeTypes.TryParse(column.Type, out var type) && type == SFDataType.TIMESTAMP_LTZ;

    private async Task<NativeStatementHandle> CreateNativeStatementAsync(SnowflakeStatementCtx ctx, bool asyncExecution, CancellationToken cancellationToken)
    {
        var statementRequest = new StatementNewRequest { ConnHandle = GetConnectionHandle() };
        var statementResponse = await _driverService.StatementNewAsync(statementRequest, cancellationToken).ConfigureAwait(false);
        var statement = new NativeStatementHandle(_driverService, statementResponse.StmtHandle, _logger);
        try
        {
            await _driverService.StatementSetSqlQueryAsync(statement.BuildSetSqlQueryRequest(ctx.CommandText), cancellationToken).ConfigureAwait(false);

            var options = statement
                .BuildSetOptionsRequest()
                .WithQueryTag(ctx.QueryTag)
                .WithMultiStatementCount(ctx.Bindings.MultiStatementCount)
                .WithAsyncExecution(asyncExecution);

            if (!options.IsEmpty)
                await _driverService.StatementSetOptionsAsync(options.Build(), cancellationToken).ConfigureAwait(false);

            return statement;
        }
        catch
        {
            statement.Dispose();
            throw;
        }
    }

    private SnowflakeException MapUniversalCoreException(Exception ex, OperationScope scope, bool mapLastQuery = true) => ex switch
    {
        ServiceException serviceException => MapUniversalCoreError(serviceException, scope, mapLastQuery),
        TransportException transportException => MapUniversalCoreError(transportException, scope),
        OperationCanceledException => scope.ToCancellationException(ex, null, null),
        _ => new SnowflakeDriverException(SFError.INTERNAL_ERROR, null, ex, ex.Message)
    };

    private static void EnrichException(SnowflakeException exception, QueryId queryId) => exception.QueryId ??= queryId.Value;

    private SnowflakeException MapUniversalCoreError(ServiceException exception, OperationScope scope, bool mapLastQuery)
    {
        var error = exception.Error;
        var queryId = error.HasQueryId ? error.QueryId : null;

        if (mapLastQuery)
            SetLastQueryId(queryId);

        // The ServiceException is not passed on as the cause, for the reason given on SnowflakeException.FromCore.
        return error.Kind == ErrorKind.Cancelled
            ? scope.ToCancellationException(null, error, queryId)
            : SnowflakeException.FromCore(exception);
    }

    private static SnowflakeException MapUniversalCoreError(TransportException exception, OperationScope scope) =>
        scope.Token.IsCancellationRequested
            ? scope.ToCancellationException(exception, null, null)
            : SnowflakeException.FromCore(exception);

    private static SnowflakeException MapChildException(Exception ex, string queryId, CancellationToken cancellationToken) => ex switch
    {
        ServiceException { Error.Kind: ErrorKind.Cancelled } => new SnowflakeCancellationException(SFError.QUERY_CANCELLED, queryId, ex),
        ServiceException serviceException => SnowflakeException.FromCore(serviceException),
        TransportException when cancellationToken.IsCancellationRequested => new SnowflakeCancellationException(SFError.QUERY_CANCELLED, queryId, ex),
        TransportException transportException => SnowflakeException.FromCore(transportException),
        OperationCanceledException => new SnowflakeCancellationException(SFError.QUERY_CANCELLED, queryId, ex),
        _ => throw new NotSupportedException($"Provided variant ({ex.GetType().Name}) is not supported!"),
    };

    private static SnowflakeDriverException UnexpectedResult(ExecuteQueryResponse response) =>
        new(SFError.INTERNAL_ERROR, null, $"sf_core returned an unexpected query result: {response.ResultCase}.");

    private ConnectionHandle GetConnectionHandle() =>
        _connection.ConnHandle ?? throw new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);

    private void SetLastQueryId(string? queryId)
    {
        if (string.IsNullOrEmpty(queryId))
        {
            _logger.LogDebug("Trying to set empty last query id, skipping..");
            return;
        }

        _lastQueryId = queryId;
    }

    private OperationScope Register(OperationScope scope)
    {
        lock (_lock)
        {
            if (_inFlight is null)
            {
                _inFlight = scope;
                scope.Owner = this;
                return scope;
            }
        }

        scope.Dispose();
        throw new SnowflakeDriverException(SFError.STATEMENT_ALREADY_RUNNING_QUERY, null);
    }

    private void Unregister(OperationScope scope)
    {
        lock (_lock)
        {
            if (scope.Equals(_inFlight))
                _inFlight = null;
        }
    }

    /// <summary>
    /// The cancellation state of one operation: the token it observes, why that token may have been
    /// cancelled, and how a cancelled execution is reported to the caller.
    /// </summary>
    private sealed class OperationScope : IDisposable
    {
        private readonly CancellationTokenSource _cancellation;
        private readonly CancellationToken _callerToken;
        private readonly bool _isAsyncCaller;
        private readonly int _timeoutSeconds;
        private volatile bool _cancelRequested;

        private OperationScope(CancellationTokenSource cancellation, TimeSpan? timeout)
        {
            _cancellation = cancellation;
            if (timeout is not { } commandTimeout)
                return;

            _timeoutSeconds = (int)commandTimeout.TotalSeconds;
            _cancellation.CancelAfter(commandTimeout);
        }

        private OperationScope(TimeSpan? timeout, CancellationToken callerToken)
            : this(CancellationTokenSource.CreateLinkedTokenSource(callerToken), timeout)
        {
            _callerToken = callerToken;
            _isAsyncCaller = true;
        }

        internal SnowflakeStatement? Owner { get; set; }

        internal CancellationToken Token => _cancellation.Token;

        public void Dispose()
        {
            Owner?.Unregister(this);
            _cancellation.Dispose();
        }

        internal static OperationScope Sync(TimeSpan? timeout) =>
            new(new CancellationTokenSource(), timeout);

        internal static OperationScope Async(TimeSpan? timeout, CancellationToken callerToken) =>
            new(timeout, callerToken);

        /// <summary>Cancels the operation on behalf of <see cref="SnowflakeDbCommand.Cancel"/>.</summary>
        internal void RequestCancel()
        {
            _cancelRequested = true;
            try
            {
                _cancellation.Cancel();
            }
            catch (ObjectDisposedException)
            {
                // The operation completed concurrently; there is nothing left to cancel.
            }
        }

        /// <summary>
        /// Describes a cancelled execution in backward-compatible way: the caller's token gives
        /// QUERY_CANCELLED and an async timeout gives REQUEST_TIMEOUT, both as <see cref="OperationCanceledException"/>.
        /// <see cref="SnowflakeDbCommand.Cancel"/> and sync timeouts give the server's 604 when the abort
        /// reached a running query, and QUERY_CANCELLED otherwise.
        /// </summary>
        internal SnowflakeException ToCancellationException(Exception? cause, DriverException? coreError, string? queryId)
        {
            if (_callerToken.IsCancellationRequested)
                return new SnowflakeCancellationException(SFError.QUERY_CANCELLED, queryId, cause);

            if (_isAsyncCaller && !_cancelRequested && _timeoutSeconds > 0 && Token.IsCancellationRequested)
                return new SnowflakeCancellationException(SFError.REQUEST_TIMEOUT, queryId, cause, _timeoutSeconds);

            var abortReachedRunningQuery = coreError is { HasCancellationAbortOutcome: true, CancellationAbortOutcome: CancellationAbortOutcome.Aborted or CancellationAbortOutcome.NotConfirmed };
            return abortReachedRunningQuery
                ? new SnowflakeServerException(QueryCanceledSqlState.ToString(), QueryCanceledVendorCode, QueryCanceledMessage, queryId, cause)
                : new SnowflakeDriverException(SFError.QUERY_CANCELLED, queryId, cause);
        }
    }
}
