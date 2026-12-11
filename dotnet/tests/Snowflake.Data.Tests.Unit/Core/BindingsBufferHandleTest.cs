using System.Runtime.InteropServices;
using System.Text;
using Snowflake.Data.Interop;
using Snowflake.Data.Interop.Handles;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Core;

[Trait("Category", "Unit")]
public sealed class BindingsBufferHandleTest
{
    private static readonly byte[] Json = Encoding.UTF8.GetBytes("""{"1":{"type":"TEXT","value":"zażółć"}}""");

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TestProtoPointsAtAnUnmanagedCopyOfTheJson()
    {
        using var handle = new BindingsBufferHandle(Json, QueryBindings.BindingTypeOneofCase.Json);

        var bindings = handle.ToProto();

        Assert.Equal(QueryBindings.BindingTypeOneofCase.Json, bindings.BindingTypeCase);
        Assert.Equal(Json.Length, bindings.Json.Length);
        Assert.Equal(Json, ReadBindings(bindings));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TestCopyIsIndependentOfTheSourceArray()
    {
        var source = (byte[])Json.Clone();
        using var handle = new BindingsBufferHandle(source, QueryBindings.BindingTypeOneofCase.Json);

        Array.Clear(source, 0, source.Length);

        Assert.Equal(Json, ReadBindings(handle.ToProto()));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void TestClosedHandleRefusesToPassItsAddress()
    {
        var handle = new BindingsBufferHandle(Json, QueryBindings.BindingTypeOneofCase.Json);

        handle.Dispose();

        Assert.True(handle.IsClosed);
        Assert.Throws<ObjectDisposedException>(() => handle.ToProto());
    }

    private static byte[] ReadBindings(QueryBindings bindings)
    {
        var copy = new byte[bindings.Json.Length];
        Marshal.Copy(PtrCodec.Decode64(bindings.Json.Value.Span), copy, 0, copy.Length);
        return copy;
    }
}
