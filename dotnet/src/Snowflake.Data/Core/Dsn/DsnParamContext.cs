using Microsoft.Extensions.Logging;

namespace Snowflake.Data.Core.Dsn;

/// <summary>What a handler or validator knows about the parameter it runs for.</summary>
/// <param name="ParamName">The name of the parameter being handled, as declared in its <see cref="DsnParam{T}"/>.</param>
/// <param name="RawValue">
/// The parameter's value as the caller wrote it in the connection string, before <see cref="System.Data.Common.DbConnectionStringBuilder"/>
/// removed quotes and whitespace; <see langword="null"/> when the parameter is being read, when the value was written
/// through the builder's indexer or as a default, or when <see cref="RawConnectionString.Tokenize"/> found no such
/// pair.
/// </param>
/// <param name="Logger">The logger the handler or validator reports to.</param>
internal sealed record DsnParamContext(string ParamName, string? RawValue, ILogger Logger);
