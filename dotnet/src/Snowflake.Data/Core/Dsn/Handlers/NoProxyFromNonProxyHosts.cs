using System.Net;
using Microsoft.Extensions.Logging;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Logging;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Reads NO_PROXY from NONPROXYHOSTS when the caller did not set NO_PROXY, and reads it as empty unless USEPROXY is <c>true</c>.</summary>
/// <remarks>
/// For backward compatibility, the old driver took a URL-encoded list separated by <c>|</c>, with <c>*</c> as a wildcard
/// anywhere in an entry. sf_core takes a comma-separated list of hosts. An entry is translated as follows: a scheme is
/// dropped, <c>*.host</c> becomes <c>.host</c>, and a lone <c>*</c> stays. An entry with any other wildcard has no
/// equivalent, so it is dropped with a warning. An entry with a character a host cannot contain, such as <c>,</c>,
/// whitespace or <c>/</c>, is dropped with a warning too, so it cannot add hosts or an address range to sf_core's list.
/// The old driver matched each entry against the request's scheme and host, so an entry that started with neither
/// <c>*</c> nor a scheme matched no host. sf_core matches an entry without a wildcard against the host and its
/// subdomains over every scheme, and <c>*.host</c> against the host itself too.
/// </remarks>
internal sealed class NoProxyFromNonProxyHosts : IDsnParamReadHandler<string>
{
    private const string SchemeSeparator = "://";

    private NoProxyFromNonProxyHosts()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static NoProxyFromNonProxyHosts Instance { get; } = new();

    public string OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, string read)
    {
        if (!ProxyOnlyWithUseProxy.IsProxyEnabled(store))
            return string.Empty;

        if (read.Length != 0)
            return read;

        return store.TryReadNamed<string>(DsnParamsRegistry.NonProxyHostsName, out var legacy) && !string.IsNullOrEmpty(legacy)
            ? Translate(legacy, context.Logger)
            : string.Empty;
    }

    private static string Translate(string legacy, ILogger logger)
    {
        var entries = new List<string>();

        foreach (var raw in WebUtility.UrlDecode(legacy).Split(['|'], StringSplitOptions.RemoveEmptyEntries))
        {
            var entry = StripScheme(raw.Trim());

            if (entry.Length == 0)
                continue;

            if (!entry.All(IsHostCharacter))
                logger.NonProxyHostEntryNotAHost(DsnParamsRegistry.NonProxyHostsName);
            else if (entry == "*" || entry.IndexOf('*') < 0)
                entries.Add(entry);
            else if (entry.Length > 2 && entry.StartsWith("*.", StringComparison.Ordinal) && entry.IndexOf('*', 1) < 0)
                entries.Add(entry.Substring(1));
            else
                logger.NonProxyHostEntryNotSupported(DsnParamsRegistry.NonProxyHostsName, entry);
        }

        return string.Join(",", entries);
    }

    private static bool IsHostCharacter(char c) =>
        c is (>= 'a' and <= 'z') or (>= 'A' and <= 'Z') or (>= '0' and <= '9') or '.' or '-' or '_' or ':' or '[' or ']' or '*';

    private static string StripScheme(string entry)
    {
        var index = entry.IndexOf(SchemeSeparator, StringComparison.Ordinal);
        return index < 0 ? entry : entry.Substring(index + SchemeSeparator.Length);
    }
}
