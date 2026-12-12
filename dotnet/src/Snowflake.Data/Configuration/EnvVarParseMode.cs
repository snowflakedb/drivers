namespace Snowflake.Data.Configuration;

internal enum EnvVarParseMode
{
    Default,
    FromSeconds,

    /// <summary>
    /// A <see cref="bool"/> variable that is <c>true</c> whenever it is set, including to an empty value or to
    /// <c>false</c>.
    /// </summary>
    Presence,

    /// <summary>
    /// A <see cref="bool"/> variable that is <c>true</c> only for <c>true</c> in any letter case or <c>1</c>, with no
    /// surrounding whitespace, and <c>false</c> for any other value. This matches sf_core <c>env_flag</c>.
    /// </summary>
    TrueOrOne,

    /// <summary>
    /// A <see cref="bool"/> variable that reads <c>true</c>, <c>1</c>, <c>yes</c> or <c>on</c> as <c>true</c> and
    /// <c>false</c>, <c>0</c>, <c>no</c> or <c>off</c> as <c>false</c>, in any letter case and with no surrounding
    /// whitespace. Any other value does not parse. This matches sf_core <c>parse_bool_token</c>.
    /// </summary>
    BoolToken
}
