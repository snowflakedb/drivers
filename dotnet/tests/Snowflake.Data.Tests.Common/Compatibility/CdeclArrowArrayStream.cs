using System.Runtime.InteropServices;
using Apache.Arrow.C;
using Apache.Arrow.Ipc;
using Snowflake.Data.Interop;
#if !NETFRAMEWORK
using System.Runtime.CompilerServices;
#endif

namespace Snowflake.Data.Tests.Compatibility;

/// <summary>
/// Exports an <see cref="IArrowArrayStream"/> as an Arrow C stream whose callbacks use the Cdecl calling convention,
/// as sf_core's callbacks do.
/// </summary>
/// <remarks>
/// <para>
/// The driver calls every stream callback as Cdecl. Apache.Arrow's exported callbacks declare no calling convention,
/// so they use the platform default, which is StdCall on 32-bit Windows. Calling a StdCall callback as Cdecl pops its
/// arguments twice, and the stack pointer is wrong until the caller's frame ends. On other platforms the two
/// conventions are the same.
/// </para>
/// <para>
/// Each callback here forwards to a stream Apache.Arrow exports, which <c>private_data</c> points to, and calls it
/// with Apache.Arrow's convention. Releasing the stream releases and frees that inner stream.
/// </para>
/// </remarks>
internal static unsafe class CdeclArrowArrayStream
{
#if NETFRAMEWORK
    // Static initializers run in textual order, so each delegate instance is declared before the function pointer made
    // from it. A pointer declared first would be created from a null delegate.
    private static readonly GetSchemaDelegate GetSchemaDelegateInstance = GetSchemaCallback;
    private static readonly GetNextDelegate GetNextDelegateInstance = GetNextCallback;
    private static readonly GetLastErrorDelegate GetLastErrorDelegateInstance = GetLastErrorCallback;
    private static readonly ReleaseDelegate ReleaseDelegateInstance = ReleaseCallback;
    private static readonly nint GetSchemaPtr = Marshal.GetFunctionPointerForDelegate(GetSchemaDelegateInstance);
    private static readonly nint GetNextPtr = Marshal.GetFunctionPointerForDelegate(GetNextDelegateInstance);
    private static readonly nint GetLastErrorPtr = Marshal.GetFunctionPointerForDelegate(GetLastErrorDelegateInstance);
    private static readonly nint ReleasePtr = Marshal.GetFunctionPointerForDelegate(ReleaseDelegateInstance);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int GetSchemaDelegate(ArrowArrayStreamAbi* stream, CArrowSchema* schema);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate int GetNextDelegate(ArrowArrayStreamAbi* stream, CArrowArray* array);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate byte* GetLastErrorDelegate(ArrowArrayStreamAbi* stream);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate void ReleaseDelegate(ArrowArrayStreamAbi* stream);
#else
    private static readonly nint GetSchemaPtr = (nint)(delegate* unmanaged[Cdecl]<ArrowArrayStreamAbi*, CArrowSchema*, int>)&GetSchemaCallback;
    private static readonly nint GetNextPtr = (nint)(delegate* unmanaged[Cdecl]<ArrowArrayStreamAbi*, CArrowArray*, int>)&GetNextCallback;
    private static readonly nint GetLastErrorPtr = (nint)(delegate* unmanaged[Cdecl]<ArrowArrayStreamAbi*, byte*>)&GetLastErrorCallback;
    private static readonly nint ReleasePtr = (nint)(delegate* unmanaged[Cdecl]<ArrowArrayStreamAbi*, void>)&ReleaseCallback;
#endif

    /// <summary>Fills the stream struct at <paramref name="stream"/> with a live stream reading <paramref name="source"/>.</summary>
    /// <remarks>Releasing the stream disposes <paramref name="source"/>.</remarks>
    internal static void Export(IArrowArrayStream source, ArrowArrayStreamAbi* stream)
    {
        var inner = CArrowArrayStream.Create();
        CArrowArrayStreamExporter.ExportArrayStream(source, inner);
        stream->GetSchema = GetSchemaPtr;
        stream->GetNext = GetNextPtr;
        stream->GetLastError = GetLastErrorPtr;
        stream->Release = ReleasePtr;
        stream->PrivateData = (nint)inner;
    }

    /// <summary>
    /// Imports the live stream at <paramref name="stream"/>, which <see cref="Export"/> filled, and leaves the struct
    /// released.
    /// </summary>
    /// <remarks>
    /// Apache.Arrow imports the inner stream it exported, so every callback runs with Apache.Arrow's own convention.
    /// Disposing the imported stream disposes the source.
    /// </remarks>
    /// <exception cref="ArgumentException">The stream is released or was not filled by <see cref="Export"/>.</exception>
    internal static IArrowArrayStream Import(ArrowArrayStreamAbi* stream)
    {
        var inner = (CArrowArrayStream*)LiveInner(stream);
        stream->Release = 0;
        stream->PrivateData = 0;
        try
        {
            return CArrowArrayStreamImporter.ImportArrayStream(inner);
        }
        catch
        {
            var abi = (ArrowArrayStreamAbi*)inner;
            if (abi->Release != 0)
                CallRelease(abi);
            throw;
        }
        finally
        {
            CArrowArrayStream.Free(inner);
        }
    }

    /// <summary>
    /// Releases the live stream at <paramref name="stream"/>, which <see cref="Export"/> filled, as its <c>release</c>
    /// callback does, and leaves the struct released.
    /// </summary>
    /// <exception cref="ArgumentException">The stream is released or was not filled by <see cref="Export"/>.</exception>
    internal static void Release(ArrowArrayStreamAbi* stream)
    {
        LiveInner(stream);
        ReleaseInner(stream);
    }

    private static ArrowArrayStreamAbi* LiveInner(ArrowArrayStreamAbi* stream)
    {
        if (stream->Release != ReleasePtr)
            throw new ArgumentException("The stream is released or was not exported with Cdecl callbacks.", nameof(stream));

        return Inner(stream);
    }

    private static ArrowArrayStreamAbi* Inner(ArrowArrayStreamAbi* stream) => (ArrowArrayStreamAbi*)stream->PrivateData;

    private static void ReleaseInner(ArrowArrayStreamAbi* stream)
    {
        var inner = Inner(stream);
        CallRelease(inner);
        CArrowArrayStream.Free((CArrowArrayStream*)inner);
        stream->PrivateData = 0;
        stream->Release = 0;
    }

    private static int CallGetSchema(ArrowArrayStreamAbi* inner, CArrowSchema* schema) =>
#if NETFRAMEWORK
        ((delegate* unmanaged[Stdcall]<ArrowArrayStreamAbi*, CArrowSchema*, int>)(void*)inner->GetSchema)(inner, schema);
#else
        ((delegate* unmanaged<ArrowArrayStreamAbi*, CArrowSchema*, int>)(void*)inner->GetSchema)(inner, schema);
#endif

    private static int CallGetNext(ArrowArrayStreamAbi* inner, CArrowArray* array) =>
#if NETFRAMEWORK
        ((delegate* unmanaged[Stdcall]<ArrowArrayStreamAbi*, CArrowArray*, int>)(void*)inner->GetNext)(inner, array);
#else
        ((delegate* unmanaged<ArrowArrayStreamAbi*, CArrowArray*, int>)(void*)inner->GetNext)(inner, array);
#endif

    private static byte* CallGetLastError(ArrowArrayStreamAbi* inner) =>
#if NETFRAMEWORK
        ((delegate* unmanaged[Stdcall]<ArrowArrayStreamAbi*, byte*>)(void*)inner->GetLastError)(inner);
#else
        ((delegate* unmanaged<ArrowArrayStreamAbi*, byte*>)(void*)inner->GetLastError)(inner);
#endif

    private static void CallRelease(ArrowArrayStreamAbi* inner)
    {
#if NETFRAMEWORK
        ((delegate* unmanaged[Stdcall]<ArrowArrayStreamAbi*, void>)(void*)inner->Release)(inner);
#else
        ((delegate* unmanaged<ArrowArrayStreamAbi*, void>)(void*)inner->Release)(inner);
#endif
    }

#if !NETFRAMEWORK
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
#endif
    private static int GetSchemaCallback(ArrowArrayStreamAbi* stream, CArrowSchema* schema) =>
        CallGetSchema(Inner(stream), schema);

#if !NETFRAMEWORK
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
#endif
    private static int GetNextCallback(ArrowArrayStreamAbi* stream, CArrowArray* array) =>
        CallGetNext(Inner(stream), array);

#if !NETFRAMEWORK
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
#endif
    private static byte* GetLastErrorCallback(ArrowArrayStreamAbi* stream) =>
        CallGetLastError(Inner(stream));

#if !NETFRAMEWORK
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
#endif
    private static void ReleaseCallback(ArrowArrayStreamAbi* stream) => ReleaseInner(stream);
}
