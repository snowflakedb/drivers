using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Dsn;

namespace Snowflake.Data.Interfaces;

/// <summary>Read and write access to the values of a connection string, for write handlers.</summary>
/// <remarks>Writes through this interface do not run handlers, so a handler cannot trigger itself.</remarks>
internal interface IDsnParamStore
{
    /// <summary>Gets the table of parameters the store's values belong to.</summary>
    DsnParamsRegistry Registry { get; }

    /// <summary>Gets the keys that are set.</summary>
    IEnumerable<string> Keys { get; }

    /// <summary>Gets the value of <paramref name="key"/>, matched case-insensitively.</summary>
    /// <returns><see langword="true"/> when the parameter is set.</returns>
    bool TryGetValue(string key, [NotNullWhen(true)] out string? value);

    /// <summary>Sets <paramref name="key"/> to <paramref name="value"/>, replacing a value under any casing of the key.</summary>
    void SetValue(string key, string value);

    /// <summary>Removes <paramref name="key"/>, matched case-insensitively; does nothing when it is not set.</summary>
    void RemoveKey(string key);
}
