using System.Runtime.InteropServices;
using Snowflake.Data.Core.CredentialManager;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interop;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Client;

/// <summary>Selects the process-wide credential manager and the token cache that matches it.</summary>
/// <remarks>
/// <see cref="GetCredentialManager"/> reads the current manager without taking the write lock
/// and without loading the native library.
/// In-memory and custom managers accept direct get, save, and remove calls. The default and file
/// managers reject those calls with <see cref="NotSupportedException"/>.
/// A null manager and a failed native configuration throw <see cref="SnowflakeDbException"/>
/// and leave the current manager in place.
/// </remarks>
public class SnowflakeCredentialManagerFactory
{
    private static readonly CredentialManagerRegistry Registry = new(
        new SfCoreTokenCacheBridge(SfCoreInteropProvider.SfCore),
        static () => RuntimeInformation.IsOSPlatform(OSPlatform.Windows),
        LoggerProvider.GetLogger<SnowflakeCredentialManagerFactory>());

    /// <summary>Installs the platform keystore.</summary>
    public static void UseDefaultCredentialManager() =>
        Invoke(static () =>
        {
            SfCoreTransport.EnsureInitialized();
            Registry.UseDefaultCredentialManager();
        });

    /// <summary>Installs the process-wide in-memory credential manager.</summary>
    /// <remarks>
    /// This registers native callbacks, so the secondary-AppDomain limit described on
    /// <see cref="SetCredentialManager(ISnowflakeCredentialManager)"/> applies to the in-memory manager too.
    /// </remarks>
    public static void UseInMemoryCredentialManager() =>
        Invoke(static () =>
        {
            SfCoreTransport.EnsureInitialized();
            Registry.UseInMemoryCredentialManager();
        });

    /// <summary>Installs the file store on macOS and Linux.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is running on Windows.</exception>
    public static void UseFileCredentialManager() =>
        Invoke(static () =>
        {
            Registry.EnsureFileStoreIsSupported();
            SfCoreTransport.EnsureInitialized();
            Registry.UseFileCredentialManager();
        });

    /// <summary>Installs the platform keystore on Windows. The selected manager is the default manager.</summary>
    /// <exception cref="PlatformNotSupportedException">The process is not running on Windows.</exception>
    public static void UseWindowsCredentialManager() =>
        Invoke(static () =>
        {
            Registry.EnsureWindowsStoreIsSupported();
            SfCoreTransport.EnsureInitialized();
            Registry.UseWindowsCredentialManager();
        });

    /// <summary>Installs <paramref name="customCredentialManager"/> as the process credential manager.</summary>
    /// <remarks>
    /// A custom or in-memory manager registered from a secondary AppDomain is unsupported on .NET Framework.
    /// <see cref="UseInMemoryCredentialManager"/> registers native callbacks the same way this method does.
    /// Those pointers stay registered until another manager is configured, and nothing reconfigures them
    /// when an AppDomain unloads, so unloading that domain leaves the token cache holding pointers into unloaded code.
    /// .NET (Core) has a single AppDomain that cannot be unloaded, so this applies to .NET Framework only.
    /// </remarks>
    /// <exception cref="SnowflakeDbException">
    /// <paramref name="customCredentialManager"/> is null, or native configuration of the token cache fails.
    /// A failed configuration leaves the current manager in place.
    /// </exception>
    public static void SetCredentialManager(ISnowflakeCredentialManager customCredentialManager) =>
        Invoke(() =>
        {
            if (customCredentialManager is not null)
                SfCoreTransport.EnsureInitialized();
            Registry.SetCredentialManager(customCredentialManager);
        });

    /// <summary>The manager selected by the last successful install.</summary>
    public static ISnowflakeCredentialManager GetCredentialManager() =>
        Invoke(static () => Registry.GetCredentialManager());

    private static void Invoke(Action action)
    {
        try
        {
            action();
        }
        catch (SnowflakeException carrier)
        {
            throw carrier.ToPublicException();
        }
    }

    private static T Invoke<T>(Func<T> action)
    {
        try
        {
            return action();
        }
        catch (SnowflakeException carrier)
        {
            throw carrier.ToPublicException();
        }
    }
}
