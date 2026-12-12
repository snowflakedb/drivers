namespace Snowflake.Data.Configuration;

internal enum EnvVarParseMode
{
    Default,
    FromSeconds,

    /// <summary>
    /// A <see cref="bool"/> variable that is <c>true</c> whenever it is set, including to an empty value or to
    /// <c>false</c>.
    /// </summary>
    Presence
}
