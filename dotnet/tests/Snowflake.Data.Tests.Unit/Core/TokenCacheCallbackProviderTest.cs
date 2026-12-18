using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Client;
using Snowflake.Data.Interop;
using Snowflake.Data.Interop.Callback;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Tests.Core;

/// <summary>
/// Defensive branches of <see cref="TokenCacheCallbackProvider"/> that the stub cannot reach.
/// </summary>
[Collection("CustomLogger")]
[Trait("Category", "Unit")]
public sealed unsafe class TokenCacheCallbackProviderTest : IDisposable
{
    private readonly ILogger _previous;

    public TokenCacheCallbackProviderTest() => _previous = CustomLoggerHolder.Current;

    private delegate void ManagerAction(void* userData);

    public void Dispose() => CustomLoggerHolder.Set(_previous);

    [SnowflakeFact]
    public void CallbackStruct_OffsetsMatchTheNativeStruct()
    {
        Assert.Equal(6 * nint.Size, sizeof(SfCoreTokenCacheCallbacks));
        SfCoreTokenCacheCallbacks callbacks = default;
        var start = (byte*)&callbacks;
        Assert.Equal((nint)0, FieldOffset(start, &callbacks.UserData));
        Assert.Equal(nint.Size, FieldOffset(start, &callbacks.Get));
        Assert.Equal(nint.Size * 2, FieldOffset(start, &callbacks.Save));
        Assert.Equal(nint.Size * 3, FieldOffset(start, &callbacks.Remove));
        Assert.Equal(nint.Size * 4, FieldOffset(start, &callbacks.Free));
        Assert.Equal(nint.Size * 5, FieldOffset(start, &callbacks.Release));
    }

    [SnowflakeFact]
    public void Get_NullOutPointers_ReturnsError()
    {
        WithManager(new FixedCredentialManager("token"), userData =>
        {
            var key = Encoding.UTF8.GetBytes("key");
            nuint outLen = 0;
            fixed (byte* keyPtr = key)
            {
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, null, &outLen));
                byte* outPtr = null;
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, null));
            }
        });
    }

    [SnowflakeFact]
    public void Get_NullKeyPointerWithLength_ReturnsError()
    {
        WithManager(new FixedCredentialManager("token"), userData =>
        {
            byte* outPtr = null;
            nuint outLen = 0;
            var status = TokenCacheCallbackProvider.GetCallback(userData, null, 1, &outPtr, &outLen);
            Assert.Equal((uint)TokenCacheStatus.Error, status);
            Assert.True(outPtr == null);
            Assert.Equal((nuint)0, outLen);
        });
    }

    [SnowflakeFact]
    public void Get_LengthAboveIntMax_ReturnsError()
    {
        WithManager(new FixedCredentialManager("token"), userData =>
        {
            byte probe = 0;
            byte* outPtr = null;
            nuint outLen = 0;
            var status = TokenCacheCallbackProvider.GetCallback(userData, &probe, (nuint)int.MaxValue + 1, &outPtr, &outLen);
            Assert.Equal((uint)TokenCacheStatus.Error, status);
            Assert.True(outPtr == null);
            Assert.Equal((nuint)0, outLen);
        });
    }

    [SnowflakeFact]
    public void GetSaveRemove_NullUserData_ReturnsError()
    {
        var key = Encoding.UTF8.GetBytes("key");
        var value = Encoding.UTF8.GetBytes("value");
        fixed (byte* keyPtr = key)
        fixed (byte* valuePtr = value)
        {
            byte* outPtr = null;
            nuint outLen = 0;
            Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(null, keyPtr, (nuint)key.Length, &outPtr, &outLen));
            Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.SaveCallback(null, keyPtr, (nuint)key.Length, valuePtr, (nuint)value.Length));
            Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.RemoveCallback(null, keyPtr, (nuint)key.Length));
        }
    }

    [SnowflakeFact]
    public void FreeCallback_NullPointer_DoesNotThrow() => TokenCacheCallbackProvider.FreeCallback(null, 0);

    [SnowflakeFact]
    public void ReleaseCallback_NullPointer_DoesNotThrow() => TokenCacheCallbackProvider.ReleaseCallback(null);

    [SnowflakeFact]
    public void GetAndSave_InvalidUtf8_ReturnsErrorWithoutCallingTheManager()
    {
        var manager = new CountingCredentialManager();
        WithManager(manager, userData =>
        {
            byte[][] invalid = [[0xFF], [0xE4, 0xB8]];
            foreach (var sequence in invalid)
            {
                fixed (byte* invalidPtr = sequence)
                {
                    byte* outPtr = null;
                    nuint outLen = 0;
                    Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(userData, invalidPtr, (nuint)sequence.Length, &outPtr, &outLen));
                    Assert.True(outPtr == null);

                    var key = Encoding.UTF8.GetBytes("key");
                    fixed (byte* keyPtr = key)
                    {
                        Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.SaveCallback(userData, keyPtr, (nuint)key.Length, invalidPtr, (nuint)sequence.Length));
                        Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.SaveCallback(userData, invalidPtr, (nuint)sequence.Length, keyPtr, (nuint)key.Length));
                    }
                }
            }
        });
        Assert.Equal(0, manager.Gets);
        Assert.Equal(0, manager.Saves);
    }

    [SnowflakeFact]
    public void GetAndSave_MultiByteUtf8_UsesByteLengthNotCharLength()
    {
        const string key = "中";
        const string token = "🔑";
        var keyBytes = Encoding.UTF8.GetBytes(key);
        var tokenBytes = Encoding.UTF8.GetBytes(token);
        Assert.NotEqual(key.Length, keyBytes.Length);
        Assert.NotEqual(token.Length, tokenBytes.Length);

        var manager = new RecordingCredentialManager(token);
        WithManager(manager, userData =>
        {
            byte* outPtr = null;
            nuint outLen = 0;
            fixed (byte* keyPtr = keyBytes)
            fixed (byte* tokenPtr = tokenBytes)
            {
                var status = TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)keyBytes.Length, &outPtr, &outLen);
                Assert.Equal((uint)TokenCacheStatus.Ok, status);
                Assert.Equal((nuint)tokenBytes.Length, outLen);
                var copied = new byte[tokenBytes.Length];
                Marshal.Copy((nint)outPtr, copied, 0, copied.Length);
                TokenCacheCallbackProvider.FreeCallback(outPtr, outLen);
                Assert.Equal(tokenBytes, copied);

                Assert.Equal((uint)TokenCacheStatus.Ok, TokenCacheCallbackProvider.SaveCallback(userData, keyPtr, (nuint)keyBytes.Length, tokenPtr, (nuint)tokenBytes.Length));
                Assert.Equal((uint)TokenCacheStatus.Ok, TokenCacheCallbackProvider.RemoveCallback(userData, keyPtr, (nuint)keyBytes.Length));
            }
        });

        Assert.Equal(key, manager.GetKey);
        Assert.Equal(key, manager.SaveKey);
        Assert.Equal(token, manager.SavedToken);
        Assert.Equal(key, manager.RemoveKey);
    }

    [SnowflakeFact]
    public void Get_LoneSurrogateToken_ReturnsErrorWithoutABuffer()
    {
        var manager = new CountingCredentialManager { Token = "\uD800" };
        WithManager(manager, userData =>
        {
            var key = Encoding.UTF8.GetBytes("key");
            byte* outPtr = null;
            nuint outLen = 0;
            fixed (byte* keyPtr = key)
            {
                var status = TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, &outLen);
                Assert.Equal((uint)TokenCacheStatus.Error, status);
                Assert.True(outPtr == null);
                Assert.Equal((nuint)0, outLen);
            }
        });
        Assert.Equal(1, manager.Gets);
    }

    [SnowflakeFact]
    public void Get_TokenAtTheByteCap_RoundTripsAndOversizedReturnsError()
    {
        var atCap = new string('x', TokenCacheCallbackProvider.MaxTokenBytes);
        WithManager(new FixedCredentialManager(atCap), userData =>
        {
            var key = Encoding.UTF8.GetBytes("key");
            byte* outPtr = null;
            nuint outLen = 0;
            fixed (byte* keyPtr = key)
            {
                var status = TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, &outLen);
                Assert.Equal((uint)TokenCacheStatus.Ok, status);
                Assert.Equal((nuint)TokenCacheCallbackProvider.MaxTokenBytes, outLen);
                var copied = new byte[(int)outLen];
                Marshal.Copy((nint)outPtr, copied, 0, copied.Length);
                TokenCacheCallbackProvider.FreeCallback(outPtr, outLen);
                Assert.Equal(atCap, Encoding.UTF8.GetString(copied));
            }
        });

        WithManager(new FixedCredentialManager(new string('x', TokenCacheCallbackProvider.MaxTokenBytes + 1)), userData =>
        {
            var key = Encoding.UTF8.GetBytes("key");
            byte* outPtr = null;
            nuint outLen = 0;
            fixed (byte* keyPtr = key)
            {
                var status = TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, &outLen);
                Assert.Equal((uint)TokenCacheStatus.Error, status);
                Assert.True(outPtr == null);
                Assert.Equal((nuint)0, outLen);
            }
        });
    }

    [SnowflakeFact]
    public void GetSaveRemove_ManagerThrows_LogsOperationAndExceptionTypeOnly()
    {
        var logger = new RecordingLogger();
        CustomLoggerHolder.Set(logger);
        WithManager(new ThrowingCredentialManager(), userData =>
        {
            var key = Encoding.UTF8.GetBytes("secret-key");
            var value = Encoding.UTF8.GetBytes("secret-token");
            fixed (byte* keyPtr = key)
            fixed (byte* valuePtr = value)
            {
                byte* outPtr = null;
                nuint outLen = 0;
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, &outLen));
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.SaveCallback(userData, keyPtr, (nuint)key.Length, valuePtr, (nuint)value.Length));
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.RemoveCallback(userData, keyPtr, (nuint)key.Length));
            }
        });

        var exceptionType = typeof(InvalidOperationException).FullName;
        (LogLevel Level, string Message, Exception? Exception)[] expected =
        [
            (LogLevel.Warning, $"Token cache Get failed with {exceptionType}", null),
            (LogLevel.Warning, $"Token cache Save failed with {exceptionType}", null),
            (LogLevel.Warning, $"Token cache Remove failed with {exceptionType}", null),
        ];
        Assert.Equal(expected, logger.Events);
        Assert.All(logger.Events, entry =>
        {
            Assert.DoesNotContain("secret-key", entry.Message);
            Assert.DoesNotContain("secret-token", entry.Message);
            Assert.DoesNotContain("failed for", entry.Message);
            Assert.Null(entry.Exception);
        });
    }

    [SnowflakeFact]
    public void Get_ThrowingLogger_StillReturnsError()
    {
        CustomLoggerHolder.Set(new ThrowingLogger());
        WithManager(new ThrowingCredentialManager(), userData =>
        {
            var key = Encoding.UTF8.GetBytes("key");
            byte* outPtr = null;
            nuint outLen = 0;
            fixed (byte* keyPtr = key)
                Assert.Equal((uint)TokenCacheStatus.Error, TokenCacheCallbackProvider.GetCallback(userData, keyPtr, (nuint)key.Length, &outPtr, &outLen));
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReleaseCallback_FreesTheHandle()
    {
        var weak = ReleaseManager();
        Collect();
        Assert.False(weak.IsAlive);
    }

    private static nint FieldOffset(byte* start, void* field) => (nint)((byte*)field - start);

    private static void WithManager(ISnowflakeCredentialManager manager, ManagerAction action)
    {
        var handle = GCHandle.Alloc(manager);
        try
        {
            action((void*)GCHandle.ToIntPtr(handle));
        }
        finally
        {
            if (handle.IsAllocated)
                handle.Free();
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference ReleaseManager()
    {
        var manager = new FixedCredentialManager("token");
        var weak = new WeakReference(manager);
        var handle = GCHandle.Alloc(manager);
        TokenCacheCallbackProvider.ReleaseCallback((void*)GCHandle.ToIntPtr(handle));
        return weak;
    }

    private static void Collect()
    {
        GC.Collect(2, GCCollectionMode.Forced, blocking: true, compacting: true);
        GC.WaitForPendingFinalizers();
        GC.Collect(2, GCCollectionMode.Forced, blocking: true, compacting: true);
    }

    private sealed class FixedCredentialManager : ISnowflakeCredentialManager
    {
        private readonly string _token;

        public FixedCredentialManager(string token) => _token = token;

        public string GetCredentials(string key) => _token;

        public void RemoveCredentials(string key)
        {
        }

        public void SaveCredentials(string key, string token)
        {
        }
    }

    private sealed class CountingCredentialManager : ISnowflakeCredentialManager
    {
        public int Gets { get; private set; }

        public int Saves { get; private set; }

        public string Token { get; set; } = "token";

        public string GetCredentials(string key)
        {
            Gets++;
            return Token;
        }

        public void RemoveCredentials(string key)
        {
        }

        public void SaveCredentials(string key, string token) => Saves++;
    }

    private sealed class RecordingCredentialManager : ISnowflakeCredentialManager
    {
        private readonly string _token;

        public RecordingCredentialManager(string token) => _token = token;

        public string? GetKey { get; private set; }

        public string? SaveKey { get; private set; }

        public string? SavedToken { get; private set; }

        public string? RemoveKey { get; private set; }

        public string GetCredentials(string key)
        {
            GetKey = key;
            return _token;
        }

        public void RemoveCredentials(string key) => RemoveKey = key;

        public void SaveCredentials(string key, string token)
        {
            SaveKey = key;
            SavedToken = token;
        }
    }

    private sealed class ThrowingCredentialManager : ISnowflakeCredentialManager
    {
        public string GetCredentials(string key) => throw new InvalidOperationException("failed for secret-key");

        public void RemoveCredentials(string key) => throw new InvalidOperationException("failed for secret-key");

        public void SaveCredentials(string key, string token) => throw new InvalidOperationException("failed for secret-token");
    }

    private sealed class RecordingLogger : ILogger
    {
        public List<(LogLevel Level, string Message, Exception? Exception)> Events { get; } = [];

        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => true;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) =>
            Events.Add((logLevel, formatter(state, exception), exception));
    }

    private sealed class ThrowingLogger : ILogger
    {
        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;

        public bool IsEnabled(LogLevel logLevel) => true;

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) =>
            throw new InvalidOperationException("logger failed");
    }
}
