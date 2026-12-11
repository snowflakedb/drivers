namespace Snowflake.Data.Interfaces;

/// <summary>
/// Hands one formatted wrapper log event to sf_core.
/// </summary>
/// <remarks>
/// <see cref="TrySend"/> returns <see langword="false"/> when sf_core did not accept the event; the caller then
/// delivers it to the host logger itself. <see cref="IsTroubleshooting"/> is <see langword="true"/> when sf_core
/// runs in troubleshooting mode, where it wants every event regardless of the host logger's level.
/// </remarks>
internal interface ICoreLogEventSink
{
    bool IsTroubleshooting { get; }

    bool TrySend(uint level, string message, string loggerName);
}
