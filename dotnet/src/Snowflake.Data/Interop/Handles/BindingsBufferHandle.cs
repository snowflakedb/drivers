using System.Runtime.InteropServices;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Interop.Handles;

/// <summary>
/// An unmanaged copy of the UTF-8 JSON bindings of one statement execution, which sf_core reads by address.
/// </summary>
/// <remarks>
/// sf_core reads the bytes in place until the call they are passed to has completed. A cancelled call still reads
/// them until sf_core reports its completion, so the handle has to outlive the awaited call, not just the request.
/// </remarks>
internal sealed class BindingsBufferHandle : SafeHandle
{
    private readonly int _length;

    /// <summary>Copies <paramref name="json"/> into unmanaged memory.</summary>
    internal BindingsBufferHandle(byte[] json) : base(nint.Zero, ownsHandle: true)
    {
        SetHandle(Marshal.AllocHGlobal(json.Length));
        Marshal.Copy(json, 0, handle, json.Length);
        _length = json.Length;
    }

    public override bool IsInvalid => handle == nint.Zero;

    /// <summary>The bindings in the form sf_core reads them.</summary>
    /// <exception cref="ObjectDisposedException">The handle is closed.</exception>
    internal QueryBindings ToProto()
    {
        if (IsClosed)
            throw new ObjectDisposedException(nameof(BindingsBufferHandle));

        return new QueryBindings { Json = new BinaryDataPtr { Value = PtrCodec.Encode64(handle), Length = _length } };
    }

    protected override bool ReleaseHandle()
    {
        Marshal.FreeHGlobal(handle);
        return true;
    }
}
