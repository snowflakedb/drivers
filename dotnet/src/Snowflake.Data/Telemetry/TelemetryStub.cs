using System.Diagnostics;

namespace Snowflake.Data.Telemetry;

// TODO(SNOW-4382577): replace StartActivity with real ActivitySource telemetry.
internal static class TelemetryStub
{
    internal static Activity? StartActivity(string name) => new(name);
}
