namespace Snowflake.Data.Interop;

/// <summary>
/// Abstraction over the raw sf_core native library calls.
/// </summary>
internal unsafe interface ISfCoreInterop
{
    /// <returns>Whether sf_core runs in troubleshooting mode.</returns>
    bool Initialize();

    nuint CallProto(string api, string method, byte* request, nuint requestLen, byte** response, nuint* responseLen);

    ulong CallProtoAsync(string api, string method, byte* request, nuint requestLen, void* userData);

    void CallProtoCancel(ulong asyncHandle);

    void CallFreeBuffer(byte* buffer, nuint responseLen);

    uint LogEvent(uint level, string message, string loggerName);
}
