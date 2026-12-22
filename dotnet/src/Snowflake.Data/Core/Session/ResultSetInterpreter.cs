using Microsoft.Extensions.Logging;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Session;

internal sealed class ResultSetInterpreter : IResultSetInterpreter
{
    private readonly ResultSetDescriptor _resultSetDescriptor;
    private readonly ILogger<ResultSetInterpreter> _logger;

    internal ResultSetInterpreter(ResultSetDescriptor resultSetDescriptor) : this(resultSetDescriptor, LoggerProvider.GetLogger<ResultSetInterpreter>())
    { }

    internal ResultSetInterpreter(ResultSetDescriptor resultSetDescriptor, ILogger<ResultSetInterpreter> logger)
    {
        _resultSetDescriptor = resultSetDescriptor;
        _logger = logger;
    }

    public int CalculateUpdateCount() =>
        _resultSetDescriptor.HasRowsAffected ? ToInt32OrMinusOne(_resultSetDescriptor.RowsAffected) : 0x0;

    public int CalculateRecordsAffected() =>
        _resultSetDescriptor.HasRowsAffected ? ToInt32OrMinusOne(_resultSetDescriptor.RowsAffected) : -0x1;

    public bool TryGetOrdinal(string name, out int ordinal)
    {
        var columns = _resultSetDescriptor.Columns;
        for (ordinal = 0; ordinal < columns.Count; ordinal++)
        {
            if (string.Equals(columns[ordinal].Name, name, StringComparison.Ordinal))
                return true;
        }

        for (ordinal = 0; ordinal < columns.Count; ordinal++)
        {
            if (string.Equals(columns[ordinal].Name, name, StringComparison.OrdinalIgnoreCase))
                return true;
        }

        ordinal = -1;
        return false;
    }

    public async Task<TimeZoneInfo> SessionTimeZoneAsync(IConnectionHandleWrapper connection, IDatabaseDriverService driverService, CancellationToken cancellationToken)
    {
        if (!connection.HonorSessionTimezone || !_resultSetDescriptor.Columns.Any(IsTimestampLtz))
            return TimeZoneInfo.Local;

        var connHandle = connection.ConnHandle ?? throw new SnowflakeDriverException(SFError.EXECUTE_COMMAND_ON_CLOSED_CONNECTION, null);
        var request = new ConnectionGetParameterRequest { ConnHandle = connHandle, Key = SessionTimeZone.ParameterName };
        var response = await driverService.ConnectionGetParameterAsync(request, cancellationToken).ConfigureAwait(false);
        var name = response.TypedValue is { ValueCase: ConfigSetting.ValueOneofCase.StringValue } setting
            ? setting.StringValue
            : null;
        return SessionTimeZone.Resolve(name, _logger);
    }

    internal static IResultSetInterpreter Create(ResultSetDescriptor resultSetDescriptor) => new ResultSetInterpreter(resultSetDescriptor);

    private static bool IsTimestampLtz(ColumnMetadata column) =>
        SnowflakeTypes.TryParse(column.Type, out var type) && type == SFDataType.TIMESTAMP_LTZ;

    private static int ToInt32OrMinusOne(long rowsAffected) =>
        rowsAffected is < 0x0 or > int.MaxValue ? -1 : (int)rowsAffected;
}
