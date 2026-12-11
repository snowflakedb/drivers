using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>Reads parameters by name from the table of a store.</summary>
internal static class DsnParamStoreExtensions
{
    /// <summary>Reads the parameter named <paramref name="name"/> of the store's table, running its read handlers.</summary>
    /// <returns>
    /// <see langword="true"/> when the table holds the parameter and its value is read; <see langword="false"/> when the
    /// table does not hold it, or when its value is absent or does not parse.
    /// </returns>
    internal static bool TryReadNamed<T>(this IReadOnlyDsnParamStore store, string name, [MaybeNullWhen(false)] out T read)
    {
        if (store.Registry.Find<T>(name) is { } param)
            return store.TryReadValue(param, out read, []);

        read = default;
        return false;
    }
}
