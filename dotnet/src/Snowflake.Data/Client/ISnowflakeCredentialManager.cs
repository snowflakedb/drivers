// ReSharper disable UnusedType.Global
// ReSharper disable UnusedMember.Global
namespace Snowflake.Data.Client;

public interface ISnowflakeCredentialManager
{
    /// <summary>
    /// Returns the credential stored for <paramref name="key"/>, or <see cref="string.Empty"/> when nothing is stored.
    /// </summary>
    /// <param name="key">The key the credential was stored under.</param>
    /// <returns>The stored credential, or <see cref="string.Empty"/> when the key is absent.</returns>
    /// <exception cref="ArgumentNullException"><paramref name="key"/> is null.</exception>
    string GetCredentials(string key);

    /// <summary>Removes <paramref name="key"/> when it is present. A missing key is left unchanged.</summary>
    /// <param name="key">The key to remove.</param>
    /// <exception cref="ArgumentNullException"><paramref name="key"/> is null.</exception>
    void RemoveCredentials(string key);

    /// <summary>
    /// Inserts or replaces the credential for <paramref name="key"/>. A null <paramref name="token"/> is stored as empty.
    /// </summary>
    /// <param name="key">The key to write.</param>
    /// <param name="token">The credential value. Null is stored as <see cref="string.Empty"/>.</param>
    /// <exception cref="ArgumentNullException"><paramref name="key"/> is null.</exception>
    void SaveCredentials(string key, string token);
}
