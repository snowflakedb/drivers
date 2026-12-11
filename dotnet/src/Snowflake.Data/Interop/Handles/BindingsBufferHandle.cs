using System.Runtime.InteropServices;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Interop.Handles;

/// <summary>
/// An unmanaged copy of the bindings of one statement execution, which sf_core reads by address: UTF-8 JSON sent
/// with the query, or a CSV file sf_core uploads to the bind stage.
/// </summary>
/// <remarks>
/// sf_core reads the bytes in place until the call they are passed to has completed. A cancelled call still reads
/// them until sf_core reports its completion, so the handle has to outlive the awaited call, not just the request.
/// </remarks>
internal sealed class BindingsBufferHandle : SafeHandle
{
    private readonly int _length;
    private readonly QueryBindings.BindingTypeOneofCase _encoding;

    /// <summary>Copies <paramref name="bindings"/>, encoded as <paramref name="encoding"/>, into unmanaged memory.</summary>
    internal BindingsBufferHandle(byte[] bindings, QueryBindings.BindingTypeOneofCase encoding) : base(nint.Zero, ownsHandle: true)
    {
        SetHandle(Marshal.AllocHGlobal(bindings.Length));
        Marshal.Copy(bindings, 0, handle, bindings.Length);
        _length = bindings.Length;
        _encoding = encoding;
    }

    public override bool IsInvalid => handle == nint.Zero;

    /// <summary>The bindings in the form sf_core reads them.</summary>
    /// <exception cref="ObjectDisposedException">The handle is closed.</exception>
    internal QueryBindings ToProto()
    {
        if (IsClosed)
            throw new ObjectDisposedException(nameof(BindingsBufferHandle));

        var pointer = new BinaryDataPtr { Value = PtrCodec.Encode64(handle), Length = _length };
        return _encoding == QueryBindings.BindingTypeOneofCase.Csv ? new QueryBindings { Csv = pointer } : new QueryBindings { Json = pointer };
    }

    protected override bool ReleaseHandle()
    {
        Marshal.FreeHGlobal(handle);
        return true;
    }
}
