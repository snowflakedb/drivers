namespace Snowflake.Data.Configuration;

internal readonly record struct EnvVar<T>(string Name, T DefaultValue, EnvVarParseMode ParseMode = EnvVarParseMode.Default);
