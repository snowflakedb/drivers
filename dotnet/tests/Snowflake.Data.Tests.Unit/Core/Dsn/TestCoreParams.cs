using Snowflake.Data.Core.Dsn;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

/// <summary>Builds the <see cref="CoreParam"/> a test parameter forwarded to sf_core is sent as.</summary>
internal static class TestCoreParams
{
    /// <summary>
    /// Gets an sf_core parameter whose dotnet name is <paramref name="name"/> and whose canonical name is
    /// <paramref name="name"/> lower-cased, with no alternative names.
    /// </summary>
    /// <typeparam name="T">The type the test parameter reads its value as; the value type is one that accepts it.</typeparam>
    internal static CoreParam Named<T>(string name) => new(name.ToLowerInvariant(), name, [], ValueTypeFor(typeof(T)));

    private static CoreValueType ValueTypeFor(Type type)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        if (type == typeof(bool))
            return CoreValueType.Bool;
        if (type == typeof(int) || type == typeof(long) || type == typeof(TimeSpan))
            return CoreValueType.Int;
        if (type == typeof(double))
            return CoreValueType.Double;

        return CoreValueType.String;
    }
}
