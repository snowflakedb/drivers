using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>
/// Cuts an account identifier that names a region or cloud, such as <c>myaccount.us-east-1</c>, at its first <c>.</c>,
/// and, when HOST is absent or empty, sets HOST from the full identifier.
/// </summary>
/// <remarks>
/// For backward compatibility, the login request names the account without its region, while the host built from the
/// account keeps it: <c>myaccount.us-east-1</c> logs in as <c>myaccount</c> to
/// <c>myaccount.us-east-1.snowflakecomputing.com</c>. sf_core sends the account as given and builds the host from it, so
/// the cut has to happen in the wrapper. An identifier without a <c>.</c> is left for sf_core, which builds the same
/// host from it. Underscores in the host are replaced by sf_core, unless ALLOWUNDERSCORESINHOST is true.
/// <para>
/// The handler runs when ACCOUNT is written. An empty HOST written after it replaces the host it set, and the host
/// sf_core then builds lacks the region.
/// </para>
/// </remarks>
internal sealed class SplitAccountRegion : IDsnParamWriteHandler
{
    private const string DefaultDomain = "snowflakecomputing.com";

    private SplitAccountRegion()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static SplitAccountRegion Instance { get; } = new();

    public void OnWrite(DsnParamContext context, IDsnParamStore store)
    {
        if (!store.TryGetValue(context.ParamName, out var account))
            return;

        var dot = account.IndexOf('.');
        if (dot < 0)
            return;

        var hostName = DsnParamsRegistry.Host.Name;
        if (!store.TryGetValue(hostName, out var host) || string.IsNullOrWhiteSpace(host))
            store.SetValue(hostName, $"{account}.{DefaultDomain}");

        store.SetValue(context.ParamName, account.Substring(0, dot));
    }
}
