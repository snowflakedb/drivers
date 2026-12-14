using System.Diagnostics.CodeAnalysis;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects USEPROXY set to <c>true</c> without PROXYHOST and PROXYPORT, or with PROXYUSER and without PROXYPASSWORD, with
/// <see cref="SFError.MISSING_CONNECTION_PROPERTY"/>, and with a PROXYPORT that is not a port number with
/// <see cref="SFError.INVALID_CONNECTION_STRING"/>.
/// </summary>
/// <remarks>
/// The rule is declared on USEPROXY, because a validator does not run for a parameter that is not set. PROXYHOST and
/// PROXYPORT are not required when USE_PROXY_ENV is <c>true</c>, because the proxy then comes from the environment. A
/// value that is empty or whitespace counts as not set. For backward compatibility, the proxy keys are not checked
/// unless USEPROXY is <c>true</c>.
/// </remarks>
internal sealed class ProxyKeysRequired : IDsnParamValidator<bool>
{
    private const int MaxPort = 65535;

    private ProxyKeysRequired()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static ProxyKeysRequired Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, bool read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read ? FirstFailure(store) : null;
        return error is null;
    }

    private static SnowflakeDriverException? FirstFailure(IReadOnlyDsnParamStore store)
    {
        var fromEnvironment = IsSet(store, DsnParamsRegistry.UseProxyEnvName, out var useEnv)
            && DsnParser.Instance.TryParse<bool>(useEnv, out var enabled)
            && enabled;

        if (!fromEnvironment && !IsSet(store, DsnParamsRegistry.ProxyHostName, out _))
            return Missing(DsnParamsRegistry.ProxyHostName);

        if (IsSet(store, DsnParamsRegistry.ProxyPortName, out var port))
        {
            if (!DsnParser.Instance.TryParse<int>(port, out var number) || number is < 1 or > MaxPort)
                return new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, $"Invalid value of parameter {DsnParamsRegistry.ProxyPortName}.");
        }
        else if (!fromEnvironment)
        {
            return Missing(DsnParamsRegistry.ProxyPortName);
        }

        if (IsSet(store, DsnParamsRegistry.ProxyUserName, out _) && !IsSet(store, DsnParamsRegistry.ProxyPasswordName, out _))
            return Missing(DsnParamsRegistry.ProxyPasswordName);

        return null;
    }

    private static SnowflakeDriverException Missing(string name) => new(SFError.MISSING_CONNECTION_PROPERTY, null, name);

    private static bool IsSet(IReadOnlyDsnParamStore store, string name, [NotNullWhen(true)] out string? value) =>
        store.TryGetValue(name, out value) && !string.IsNullOrWhiteSpace(value);
}
