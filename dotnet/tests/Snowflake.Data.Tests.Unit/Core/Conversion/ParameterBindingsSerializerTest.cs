using System.Data;
using System.Text;
using System.Text.Json;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ParameterConversion;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class ParameterBindingsSerializerTest
{
    private static readonly (object Value, string Type, string Text)[] InferredClrTypeBindingCases =
    [
        ((byte)1, "FIXED", "1"),
        ((sbyte)-1, "FIXED", "-1"),
        ((short)1, "FIXED", "1"),
        ((ushort)1, "FIXED", "1"),
        (1, "FIXED", "1"),
        (1u, "FIXED", "1"),
        (1L, "FIXED", "1"),
        (1ul, "FIXED", "1"),
        (1.5m, "FIXED", "1.5"),
        (0.1f, "REAL", "0.1"),
        (0.1d, "REAL", "0.1"),
        (true, "BOOLEAN", "True"),
        ("text", "TEXT", "text"),
        ('c', "TEXT", "c"),
        (new[] { 'a', 'b' }, "TEXT", "ab"),
        (Guid.Empty, "TEXT", "00000000-0000-0000-0000-000000000000"),
        (new DateTime(1970, 1, 1, 0, 0, 1), "TIMESTAMP_NTZ", "1000000000"),
        (new DateTimeOffset(1970, 1, 1, 0, 0, 1, TimeSpan.Zero), "TIMESTAMP_TZ", "1000000000 1440"),
        (TimeSpan.FromSeconds(1), "TIME", "1000000000"),
        (new byte[] { 0xCA }, "BINARY", "ca"),
    ];

    private readonly SnowflakeDbParameterCollection _parameters = new();

    public static TheoryData<object> MultiDimensionalArraysOfBytesOrCharacters => new()
    {
        new byte[,] { { 1, 2 } },
        new[,] { { 'a', 'b' } },
    };

    public static TheoryData<object, string, string> InferredClrTypeBindings()
    {
        var data = new TheoryData<object, string, string>();
        foreach (var (value, type, text) in InferredClrTypeBindingCases)
            data.Add(value, type, text);

        return data;
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NoParametersMeansNoBindings()
    {
        Assert.True(ParameterBindings.Resolve(_parameters).IsEmpty);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EachParameterIsAMemberKeyedByItsNameWithTypeAndValue()
    {
        Add("1", DbType.Int32, 42);
        Add("2", DbType.String, "zażółć \"quoted\"");
        Add("p3", DbType.Boolean, true);

        using var bindings = Serialize();

        var root = bindings.RootElement;
        Assert.Equal(3, root.EnumerateObject().Count());
        AssertBinding(root, "1", "FIXED", "42");
        AssertBinding(root, "2", "TEXT", "zażółć \"quoted\"");
        AssertBinding(root, "p3", "BOOLEAN", "True");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullAndDbNullValuesAreJsonNulls()
    {
        Add("1", DbType.Int64, null);
        Add("2", DbType.Date, DBNull.Value);

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", "FIXED", null);
        AssertBinding(bindings.RootElement, "2", "DATE", null);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SFDataTypeTakesPrecedenceOverDbType()
    {
        var value = new DateTimeOffset(2024, 7, 15, 13, 45, 30, 500, TimeSpan.Zero);
        _parameters.Add(new SnowflakeDbParameter("1", SFDataType.TIMESTAMP_LTZ) { DbType = DbType.Object, Value = value });

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", "TIMESTAMP_LTZ", "1721051130500000000");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DbTypeIsInferredFromTheValueWhenNotSet()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = 7 });

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", "FIXED", "7");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LaterParameterWithTheSameNameReplacesTheEarlierOne()
    {
        Add("1", DbType.Int32, 1);
        Add("1", DbType.String, "second");

        using var bindings = Serialize();

        Assert.Single(bindings.RootElement.EnumerateObject());
        AssertBinding(bindings.RootElement, "1", "TEXT", "second");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ByteArrayIsAScalarBinaryValue()
    {
        Add("1", DbType.Binary, new byte[] { 0xCA, 0xFE });

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", "BINARY", "cafe");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayOfByteArraysBindsOneBinaryRowPerElement()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = new byte[]?[] { [0xCA, 0xFE], [], null } });

        Assert.Equal("""{"1":{"type":"BINARY","value":["cafe","",null]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void CharArrayIsAScalarTextValueOfItsCharacters()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = new[] { 'a', 'b' } });

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", "TEXT", "ab");
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(InferredClrTypeBindings))]
    public void ValueOfEveryInferredClrTypeBindsWithoutAnExplicitType(object value, string type, string text)
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = value });

        using var bindings = Serialize();

        AssertBinding(bindings.RootElement, "1", type, text);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InferredClrTypeBindingsCoverEveryInferredClrType()
    {
        var covered = InferredClrTypeBindingCases.Select(binding => binding.Value.GetType());

        Assert.Equal(ParameterBindingResolver.InferredClrTypes.OrderBy(t => t.FullName), covered.OrderBy(t => t.FullName));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayValueBindsOneRowPerElement()
    {
        Add("1", DbType.Int32, new[] { 1, 2, 3 });
        Add("2", DbType.String, new[] { "a", null, "c" });

        Assert.Equal("""{"1":{"type":"FIXED","value":["1","2","3"]},"2":{"type":"TEXT","value":["a",null,"c"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayElementTypeIsInferredWhenDbTypeIsNotSet()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = new[] { 1.5d, 2.5d } });

        Assert.Equal("""{"1":{"type":"REAL","value":["1.5","2.5"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DoubleArrayBindsNullAndNonFiniteElementsAsRealText()
    {
        Add("1", DbType.Double, new object?[] { -789.012, null, double.NaN, double.PositiveInfinity, double.NegativeInfinity });

        Assert.Equal("""{"1":{"type":"REAL","value":["-789.012",null,"NaN","Infinity","-Infinity"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayElementsUseTheSFDataTypeOfTheParameter()
    {
        var oneSecondAfterEpoch = new DateTimeOffset(1970, 1, 1, 0, 0, 1, TimeSpan.Zero);
        _parameters.Add(new SnowflakeDbParameter("1", SFDataType.TIMESTAMP_LTZ) { Value = new[] { oneSecondAfterEpoch, oneSecondAfterEpoch.AddSeconds(1) } });

        Assert.Equal("""{"1":{"type":"TIMESTAMP_LTZ","value":["1000000000","2000000000"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyArrayBindsNoRowsWithAnEmptyType()
    {
        Add("1", DbType.Int32, Array.Empty<int>());

        Assert.Equal("""{"1":{"type":"","value":[]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyArrayDoesNotCheckTheDbType()
    {
        Add("1", DbType.Object, Array.Empty<object>());
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "2", Value = Array.Empty<object>() });

        Assert.Equal("""{"1":{"type":"","value":[]},"2":{"type":"","value":[]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyArrayDoesNotCheckTheSFDataType()
    {
        _parameters.Add(new SnowflakeDbParameter("1", SFDataType.VARIANT) { Value = Array.Empty<string>() });

        Assert.Equal("""{"1":{"type":"","value":[]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void MultiDimensionalArrayBindsOneRowPerElement()
    {
        Add("1", DbType.Int32, new[,] { { 1, 2 }, { 3, 4 } });

        Assert.Equal("""{"1":{"type":"FIXED","value":["1","2","3","4"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ScalarAndArrayInOneCommandAreBothSentAsGiven()
    {
        Add("1", DbType.Int32, 1);
        Add("2", DbType.Int32, new[] { 2, 3 });

        Assert.Equal("""{"1":{"type":"FIXED","value":"1"},"2":{"type":"FIXED","value":["2","3"]}}""", SerializeToJson());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayOfNullableElementsWithoutADbTypeIsAnUnsupportedType()
    {
        _parameters.Add(new SnowflakeDbParameter { ParameterName = "1", Value = new int?[] { 1, null } });

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.UNSUPPORTED_DOTNET_TYPE, exception.Error);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [MemberData(nameof(MultiDimensionalArraysOfBytesOrCharacters))]
    public void MultiDimensionalArrayOfBytesOrCharactersIsOneValueWithoutATextForm(object value)
    {
        Add("1", DbType.String, value);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ArrayElementThatCannotBeBoundFailsTheSerialization()
    {
        Add("1", DbType.Date, new object[] { new DateTime(2024, 1, 1), "not a date" });

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.INVALID_DATA_CONVERSION, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ConversionFailureOfAnyParameterFailsTheSerialization()
    {
        Add("1", DbType.Int32, 1);
        Add("2", DbType.Currency, 1.0m);

        var exception = Assert.Throws<SnowflakeDriverException>(() => ParameterBindings.Resolve(_parameters));

        Assert.Equal(SFError.UNSUPPORTED_DOTNET_TYPE, exception.Error);
    }

    private static void AssertBinding(JsonElement root, string name, string type, string? value)
    {
        var binding = root.GetProperty(name);
        Assert.Equal(2, binding.EnumerateObject().Count());
        Assert.Equal(type, binding.GetProperty("type").GetString());
        Assert.Equal(value, binding.GetProperty("value").GetString());
        if (value is null)
            Assert.Equal(JsonValueKind.Null, binding.GetProperty("value").ValueKind);
    }

    private void Add(string name, DbType dbType, object? value) =>
        _parameters.Add(new SnowflakeDbParameter { ParameterName = name, DbType = dbType, Value = value });

    private JsonDocument Serialize() => JsonDocument.Parse(ParameterBindingsSerializer.Serialize(ParameterBindings.Resolve(_parameters)));

    private string SerializeToJson() => Encoding.UTF8.GetString(ParameterBindingsSerializer.Serialize(ParameterBindings.Resolve(_parameters)));
}
