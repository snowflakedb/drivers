using Microsoft.Extensions.Logging;
using Snowflake.Data.Logging;
using Snowflake.Data.Telemetry;

namespace Snowflake.Data.Interop.Callback;

internal static unsafe class SpanCallbackProvider
{
    internal delegate bool EnqueuePayload(ReadOnlySpan<byte> payload);

    internal static void SpanCallback(byte* payload, nuint len)
    {
        try
        {
            Handle(payload, len, ProcessWide.EnqueueToExporter, ProcessWide.Logger);
        }
        catch
        {
            // Exceptions must not unwind across the native callback, including a failure to initialize the process-wide sink.
        }
    }

    internal static void Handle(byte* payload, nuint len, EnqueuePayload enqueue, ILogger logger)
    {
        try
        {
            if (payload == null)
            {
                logger.LogError("Dropped a core span: the span callback received a null payload");
                return;
            }

            if (len > int.MaxValue)
            {
                logger.LogError("Dropped a core span: the span payload of {Length} bytes exceeds {MaxLength} bytes", len, int.MaxValue);
                return;
            }

            enqueue(new ReadOnlySpan<byte>(payload, (int)len));
        }
        catch
        {
            // Exceptions must not unwind across the native callback.
        }
    }

    private abstract class LogCategory;

    private static class ProcessWide
    {
        internal static readonly ILogger Logger = LoggerProvider.GetLogger<LogCategory>();
        internal static readonly EnqueuePayload EnqueueToExporter = CoreActivityExporter.Instance.TryEnqueue;
    }
}
