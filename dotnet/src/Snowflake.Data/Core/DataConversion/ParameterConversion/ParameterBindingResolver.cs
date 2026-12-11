using System.Data;
using System.Data.Common;
using Snowflake.Data.Client;

namespace Snowflake.Data.Core.DataConversion.ParameterConversion;

/// <summary>
/// Decides the Snowflake type and text a bound parameter is sent as.
/// </summary>
/// <remarks>
/// A <see cref="SnowflakeDbParameter.SFDataType"/> other than <see cref="SFDataType.None"/> takes precedence over
/// <see cref="DbParameter.DbType"/>, which <see cref="SnowflakeDbParameter"/> infers with <see cref="InferDbType"/>
/// until it is set. An array whose elements are neither <see cref="byte"/> nor <see cref="char"/> is an array binding
/// with one row per element, in the order <c>foreach</c> visits them, so a multi-dimensional array is flattened.
/// <c>byte[]</c> is a BINARY value, <c>char[]</c> a text value, and any other array of bytes or characters a single
/// value. An empty array binding has no type, and neither <see cref="DbParameter.DbType"/> nor
/// <see cref="SnowflakeDbParameter.SFDataType"/> is checked for it.
/// </remarks>
internal static class ParameterBindingResolver
{
    private static readonly Dictionary<Type, DbType> ClrTypeDbTypes = new()
    {
        [typeof(byte)] = DbType.Byte,
        [typeof(sbyte)] = DbType.SByte,
        [typeof(short)] = DbType.Int16,
        [typeof(ushort)] = DbType.UInt16,
        [typeof(int)] = DbType.Int32,
        [typeof(uint)] = DbType.UInt32,
        [typeof(long)] = DbType.Int64,
        [typeof(ulong)] = DbType.UInt64,
        [typeof(float)] = DbType.Single,
        [typeof(double)] = DbType.Double,
        [typeof(decimal)] = DbType.Decimal,
        [typeof(bool)] = DbType.Boolean,
        [typeof(string)] = DbType.String,
        [typeof(char)] = DbType.StringFixedLength,
        [typeof(char[])] = DbType.StringFixedLength,
        [typeof(Guid)] = DbType.Guid,
        [typeof(DateTime)] = DbType.DateTime,
        [typeof(DateTimeOffset)] = DbType.DateTimeOffset,
        [typeof(TimeSpan)] = DbType.Time,
        [typeof(byte[])] = DbType.Binary,
    };

    /// <summary>The CLR types <see cref="InferDbType"/> maps to a <see cref="DbType"/> other than <see cref="DbType.Object"/>.</summary>
    internal static IEnumerable<Type> InferredClrTypes => ClrTypeDbTypes.Keys;

    /// <summary>
    /// The <see cref="DbType"/> of the CLR type of <paramref name="value"/>, or of its elements for an array binding;
    /// <see cref="DbType.Object"/> for a CLR type with no counterpart.
    /// </summary>
    internal static DbType InferDbType(object value)
    {
        var type = AsArrayBinding(value) is { } values ? values.GetType().GetElementType()! : value.GetType();
        return ClrTypeDbTypes.TryGetValue(type, out var dbType) ? dbType : DbType.Object;
    }

    /// <exception cref="Errors.SnowflakeDriverException">
    /// The value of <paramref name="parameter"/>, or an element of it, cannot be bound as its type.
    /// </exception>
    internal static ParameterBinding Resolve(DbParameter parameter)
    {
        if (AsArrayBinding(parameter.Value) is { } values)
            return ResolveArray(parameter, values);

        var type = ResolveType(parameter);
        return new ParameterBinding(type, ParameterValueConverter.ToSnowflakeText(type, parameter.Value), ArrayTexts: null);
    }

    private static ParameterBinding ResolveArray(DbParameter parameter, Array values)
    {
        if (values.Length == 0)
            return new ParameterBinding(Type: null, Text: null, ArrayTexts: []);

        var type = ResolveType(parameter);
        var texts = new string?[values.Length];
        var row = 0;
        foreach (var element in values)
            texts[row++] = ParameterValueConverter.ToSnowflakeText(type, element);

        return new ParameterBinding(type, Text: null, texts);
    }

    private static SFDataType ResolveType(DbParameter parameter) =>
        parameter is SnowflakeDbParameter { SFDataType: not SFDataType.None } snowflakeParameter
            ? snowflakeParameter.SFDataType
            : ParameterValueConverter.ToSnowflakeType(parameter.DbType);

    private static Array? AsArrayBinding(object? value)
    {
        if (value is not Array values)
            return null;

        var elementType = values.GetType().GetElementType();
        return elementType == typeof(byte) || elementType == typeof(char) ? null : values;
    }
}
