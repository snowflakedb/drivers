using System.Numerics;

namespace Snowflake.Data.Compatibility;

internal static class BigIntegerHelper
{
    internal static BigInteger FromBigEndianSigned(ReadOnlySpan<byte> bytes)
    {
#if NETFRAMEWORK
        var little = bytes.ToArray();
        Array.Reverse(little);
        return new BigInteger(little);
#else
        return new BigInteger(bytes, isUnsigned: false, isBigEndian: true);
#endif
    }
}
