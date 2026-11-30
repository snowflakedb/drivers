namespace Snowflake.Data.Tests.Interop.Compatibility;

internal static class StubLibraryNames
{
    public const string Stub = "sf_core_stub";

    // On .NET Framework the stub is loaded twice, as sf_core.dll and sf_core_stub.dll. The transport
    // calls the sf_core.dll copy, so state its calls touch, such as the callback from sf_core_init_dotnet
    // and the block_unwind release flag, exists only in that copy.
#if NETFRAMEWORK
    public const string TransportCopy = "sf_core";
#else
    public const string TransportCopy = Stub;
#endif
}
