using Snowflake.Data.Client;

namespace Snowflake.Data.Core.CredentialManager;

/// <summary>
/// Marker for a credential store sf_core owns. Direct get, save, and remove calls are rejected.
/// </summary>
/// <remarks>
/// <see cref="DefaultInstance"/> is the platform default store. <see cref="FileInstance"/> is the file store.
/// On Windows the factory selects <see cref="DefaultInstance"/> for both the default and Windows managers.
/// The <see cref="NotSupportedException"/> message names the in-memory and custom-manager alternatives.
/// </remarks>
internal sealed class SfCoreManagedCredentialManager : ISnowflakeCredentialManager
{
    /// <summary>The platform default store (Keychain on macOS, Windows Credential Manager on Windows, or the file cache on Linux).</summary>
    internal static readonly SfCoreManagedCredentialManager DefaultInstance = new("default");

    /// <summary>The sf_core file store. The factory rejects it on Windows.</summary>
    internal static readonly SfCoreManagedCredentialManager FileInstance = new("file");

    private readonly string _storeName;

    private SfCoreManagedCredentialManager(string storeName) => _storeName = storeName;

    /// <inheritdoc />
    /// <exception cref="NotSupportedException">Always. sf_core reads this store during login.</exception>
    public string GetCredentials(string key) => throw DirectCallsAreNotSupported();

    /// <inheritdoc />
    /// <exception cref="NotSupportedException">Always. sf_core removes entries in this store during login.</exception>
    public void RemoveCredentials(string key) => throw DirectCallsAreNotSupported();

    /// <inheritdoc />
    /// <exception cref="NotSupportedException">Always. sf_core writes this store during login.</exception>
    public void SaveCredentials(string key, string token) => throw DirectCallsAreNotSupported();

    private NotSupportedException DirectCallsAreNotSupported() =>
        new($"Direct credential calls are not supported for the sf_core {_storeName} store. " +
            "Call SnowflakeCredentialManagerFactory.UseInMemoryCredentialManager() or " +
            "SnowflakeCredentialManagerFactory.SetCredentialManager(ISnowflakeCredentialManager) " +
            "for a manager that accepts direct calls.");
}
