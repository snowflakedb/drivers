namespace Snowflake.Data.Compatibility;

/// <summary>
/// How parsing a finite text past the range of <see cref="float"/> or <see cref="double"/> behaves: .NET Framework
/// throws <see cref="OverflowException"/>, and .NET Core 3.0 and later return an infinity.
/// </summary>
internal static class FloatingPointParseHelper
{
    internal static bool OverflowThrows =>
#if NETFRAMEWORK
        true;
#else
        false;
#endif
}
