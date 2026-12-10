namespace Snowflake.Data.Tests.Compatibility;

public static class EnumShims
{
    public static TEnum Parse<TEnum>(string value)
        where TEnum : struct, Enum =>
        (TEnum)Enum.Parse(typeof(TEnum), value);
}
