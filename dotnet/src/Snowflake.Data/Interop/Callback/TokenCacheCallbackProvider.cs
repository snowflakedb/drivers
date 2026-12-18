using System.Diagnostics.CodeAnalysis;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Interop.Callback;

/// <summary>
/// Managed bodies of the token-cache callbacks.
/// </summary>
/// <remarks>
/// Exceptions are caught here. A callback returns <see cref="TokenCacheStatus.Error"/> or swallows the failure,
/// so nothing propagates to native code. A caught failure is logged as the operation name and exception type.
/// Keys, credential values, and exception messages are not logged.
/// </remarks>
internal static unsafe class TokenCacheCallbackProvider
{
    /// <summary>Largest UTF-8 credential <see cref="GetCallback"/> copies into a native buffer.</summary>
    internal const int MaxTokenBytes = 1024 * 1024;

    private const string GetOperation = "Get";
    private const string SaveOperation = "Save";
    private const string RemoveOperation = "Remove";

    private static readonly UTF8Encoding StrictUtf8 = new(encoderShouldEmitUTF8Identifier: false, throwOnInvalidBytes: true);

    /// <summary>
    /// Reads the credential for the UTF-8 key and returns it in a buffer <see cref="FreeCallback"/> releases.
    /// </summary>
    /// <param name="outPtr">Receives the buffer, or null when there is no credential. A null pointer is an error.</param>
    /// <param name="outLen">Receives the buffer length in bytes. A null pointer is an error.</param>
    /// <returns>
    /// The underlying value of <see cref="TokenCacheStatus.Ok"/> when <paramref name="outPtr"/> receives a non-empty UTF-8 buffer,
    /// <see cref="TokenCacheStatus.NotFound"/> when the manager returns null or an empty credential,
    /// or <see cref="TokenCacheStatus.Error"/> when the arguments are unusable, the UTF-8 size exceeds <see cref="MaxTokenBytes"/>, or the manager throws.
    /// </returns>
    internal static uint GetCallback(void* userData, byte* keyPtr, nuint keyLen, byte** outPtr, nuint* outLen)
    {
        var buf = nint.Zero;
        var bufLen = 0;
        try
        {
            if (outPtr != null)
                *outPtr = null;
            if (outLen != null)
                *outLen = 0;

            if (outPtr == null || outLen == null || !TryManager(userData, out var manager) || !TryDecodeUtf8(keyPtr, keyLen, out var key))
                return (uint)TokenCacheStatus.Error;

            var token = manager.GetCredentials(key);
            if (string.IsNullOrEmpty(token))
                return (uint)TokenCacheStatus.NotFound;

            var byteCount = StrictUtf8.GetByteCount(token);
            if (byteCount == 0)
                return (uint)TokenCacheStatus.NotFound;
            if (byteCount > MaxTokenBytes)
                return (uint)TokenCacheStatus.Error;

            bufLen = byteCount;
            buf = Marshal.AllocHGlobal(bufLen);
            fixed (char* chars = token)
                StrictUtf8.GetBytes(chars, token.Length, (byte*)buf, bufLen);

            *outPtr = (byte*)buf;
            *outLen = (nuint)byteCount;
            buf = nint.Zero;
            return (uint)TokenCacheStatus.Ok;
        }
        catch (Exception exception)
        {
            LogFailure(GetOperation, exception);
            if (buf != nint.Zero)
            {
                try
                {
                    if (bufLen > 0)
                        Zero((byte*)buf, (nuint)bufLen);
                    Marshal.FreeHGlobal(buf);
                }
                catch
                {
                    // FreeHGlobal failing still leaves the callback responsible for returning a status.
                }
            }

            if (outPtr != null)
                *outPtr = null;
            if (outLen != null)
                *outLen = 0;
            return (uint)TokenCacheStatus.Error;
        }
    }

    /// <summary>
    /// Stores the UTF-8 credential. A zero length is an empty string.
    /// </summary>
    /// <returns>
    /// The underlying value of <see cref="TokenCacheStatus.Ok"/>,
    /// or <see cref="TokenCacheStatus.Error"/> when the arguments are unusable or the manager throws.
    /// </returns>
    internal static uint SaveCallback(void* userData, byte* keyPtr, nuint keyLen, byte* valPtr, nuint valLen)
    {
        try
        {
            if (!TryManager(userData, out var manager) || !TryDecodeUtf8(keyPtr, keyLen, out var key) || !TryDecodeUtf8(valPtr, valLen, out var value))
                return (uint)TokenCacheStatus.Error;

            manager.SaveCredentials(key, value);
            return (uint)TokenCacheStatus.Ok;
        }
        catch (Exception exception)
        {
            LogFailure(SaveOperation, exception);
            return (uint)TokenCacheStatus.Error;
        }
    }

    /// <summary>
    /// Removes the credential for the UTF-8 key.
    /// </summary>
    /// <returns>
    /// The underlying value of <see cref="TokenCacheStatus.Ok"/>,
    /// or <see cref="TokenCacheStatus.Error"/> when the arguments are unusable or the manager throws.
    /// </returns>
    internal static uint RemoveCallback(void* userData, byte* keyPtr, nuint keyLen)
    {
        try
        {
            if (!TryManager(userData, out var manager) || !TryDecodeUtf8(keyPtr, keyLen, out var key))
                return (uint)TokenCacheStatus.Error;

            manager.RemoveCredentials(key);
            return (uint)TokenCacheStatus.Ok;
        }
        catch (Exception exception)
        {
            LogFailure(RemoveOperation, exception);
            return (uint)TokenCacheStatus.Error;
        }
    }

    /// <summary>Releases a buffer <see cref="GetCallback"/> allocated with <see cref="Marshal.AllocHGlobal(int)"/>. A null pointer is ignored.</summary>
    internal static void FreeCallback(byte* ptr, nuint len)
    {
        try
        {
            if (ptr == null)
                return;

            if (len > 0)
                Zero(ptr, len);
            Marshal.FreeHGlobal((nint)ptr);
        }
        catch
        {
            // A failure while freeing the buffer does not cross the FFI boundary.
        }
    }

    /// <summary>
    /// Drops the <see cref="GCHandle"/> stored in <paramref name="userData"/>.
    /// A null pointer is ignored. Native code calls this at most once per successful registration.
    /// </summary>
    internal static void ReleaseCallback(void* userData)
    {
        try
        {
            if (userData == null)
                return;

            GCHandle.FromIntPtr((nint)userData).Free();
        }
        catch
        {
            // A failure while releasing the host pointer does not cross the FFI boundary.
        }
    }

    private static bool TryManager(void* userData, [NotNullWhen(true)] out ISnowflakeCredentialManager? manager)
    {
        manager = null;
        if (userData == null)
            return false;

        manager = GCHandle.FromIntPtr((nint)userData).Target as ISnowflakeCredentialManager;
        return manager != null;
    }

    /// <summary>
    /// Decodes <paramref name="len"/> UTF-8 bytes at <paramref name="ptr"/>.
    /// A zero length is an empty string. A null pointer with a non-zero length, or a length above
    /// <see cref="int.MaxValue"/>, is rejected. Invalid UTF-8 throws.
    /// </summary>
    private static bool TryDecodeUtf8(byte* ptr, nuint len, out string text)
    {
        if (len > (nuint)int.MaxValue || (len > 0 && ptr == null))
        {
            text = string.Empty;
            return false;
        }

        text = len == 0 ? string.Empty : StrictUtf8.GetString(ptr, (int)len);
        return true;
    }

    // Volatile.Write keeps these stores. A plain assignment can be dropped when the buffer is freed on the next line.
    private static void Zero(byte* ptr, nuint len)
    {
        var cursor = ptr;
        for (nuint i = 0; i < len; i++)
        {
            Volatile.Write(ref cursor[0], (byte)0);
            cursor++;
        }
    }

    private static void LogFailure(string operation, Exception exception)
    {
        try
        {
            CustomLoggerHolder.Current.LogWarning(
                "Token cache {Operation} failed with {ExceptionType}",
                operation,
                exception.GetType().FullName);
        }
        catch
        {
            // A failure while logging does not cross the FFI boundary.
        }
    }
}
