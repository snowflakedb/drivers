extern alias OldDriver;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;
using NewSnowflakeAuthenticationException = Snowflake.Data.Client.SnowflakeAuthenticationException;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.Wiremock;

[CollectionDefinition(nameof(ProxyTestCollection), DisableParallelization = true)]
public sealed class ProxyTestCollection
{
}

[Collection(nameof(ProxyTestCollection))]
[Trait("Category", "Wiremock")]
public sealed class ProxyTest : E2ETestBase
{
    private const string UnresolvableHost = "nonexistent.invalid";
    private const int UnresolvablePort = 8090;
    private const string LoginMapping = "auth/login_success_any.json";
    private const string LoginUrlFragment = "/session/v1/login-request";
    private static readonly string[] ProxyEnvironmentVariables = ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "NO_PROXY", "no_proxy"];

    public ProxyTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    // Scenario: should route request through proxy when proxy host and port are configured
    [SnowflakeFact]
    public async Task ShouldRouteRequestThroughProxyWhenProxyHostAndPortAreConfiguredAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given a forward-proxy WireMock serving a canned login response
        using var proxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);

        // When the driver connects with the proxy host and port pointing at the proxy
        using var connection = CreateConnection(ProxyHostAndPortSettings(proxy));
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Then the connect succeeds and the proxy received the login request
        Assert.Equal(ConnectionState.Open, connection.State);
        Assert.NotEmpty(await LoginRequestsAsync(proxy, ct).ConfigureAwait(false));
    }

    // Scenario: should bypass proxy when the target host is excluded from proxying
    [SnowflakeFact]
    public async Task ShouldBypassProxyWhenTheTargetHostIsExcludedFromProxyingAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given a forward-proxy WireMock serving a canned login response
        using var proxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);

        // When the driver connects with a proxy and the target host excluded from proxying
        using var connection = CreateConnection(
            [.. ProxyHostAndPortSettings(proxy), NonProxyHostsSetting()]);
        await AssertConnectFailsAsync(connection, ct).ConfigureAwait(false);

        // Then the connect fails and the proxy received no requests
        Assert.Empty(await LoginRequestsAsync(proxy, ct).ConfigureAwait(false));
    }

    // Scenario: should route request through proxy when proxy env vars are enabled
    [SnowflakeFact]
    public async Task ShouldRouteRequestThroughProxyWhenProxyEnvVarsAreEnabledAsync()
    {
        Skip.OnOldDriver("BD#proxy-keys-accept-core-names", "the old driver never reads proxy env vars");
        var ct = TestContext.Current.CancellationToken;
        // Given HTTP_PROXY env var points at a forward-proxy WireMock
        using var proxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);
        using var environment = new ProxyEnvironment(("HTTP_PROXY", $"http://localhost:{proxy.HttpPort}"));

        // When the driver connects with proxy env vars enabled
        using var connection = CreateConnection("useProxy=true", "use_proxy_env=true");
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Then the connect succeeds and the proxy received the login request
        Assert.Equal(ConnectionState.Open, connection.State);
        Assert.NotEmpty(await LoginRequestsAsync(proxy, ct).ConfigureAwait(false));
    }

    // Scenario: should ignore proxy env vars by default
    [SnowflakeFact]
    public async Task ShouldIgnoreProxyEnvVarsByDefaultAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given HTTP_PROXY env var points at a forward-proxy WireMock
        using var proxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);
        using var environment = new ProxyEnvironment(("HTTP_PROXY", $"http://localhost:{proxy.HttpPort}"));

        // When the driver connects without proxy env vars enabled
        using var connection = CreateConnection();
        await AssertConnectFailsAsync(connection, ct).ConfigureAwait(false);

        // Then the connect fails and the proxy received no requests
        Assert.Empty(await LoginRequestsAsync(proxy, ct).ConfigureAwait(false));
    }

    // Scenario: should prefer explicit proxy_host over HTTP_PROXY env var
    [SnowflakeFact]
    public async Task ShouldPreferExplicitProxyHostOverHttpProxyEnvVarAsync()
    {
        var ct = TestContext.Current.CancellationToken;
        // Given two forward-proxy WireMock instances are running
        using var firstProxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);
        using var secondProxy = await E2EWiremock.StartWithMappingsAsync(ct, LoginMapping).ConfigureAwait(false);
        // And HTTP_PROXY env var points at the second proxy
        using var environment = new ProxyEnvironment(("HTTP_PROXY", $"http://localhost:{secondProxy.HttpPort}"));

        // When the driver connects with proxy_host pointing at the first proxy
        using var connection = CreateConnection([.. ProxyHostAndPortSettings(firstProxy), "use_proxy_env=true"]);
        await connection.OpenAsync(ct).ConfigureAwait(false);

        // Then only the first proxy received the login request
        Assert.NotEmpty(await LoginRequestsAsync(firstProxy, ct).ConfigureAwait(false));
        Assert.Empty(await LoginRequestsAsync(secondProxy, ct).ConfigureAwait(false));
    }

    private static async Task AssertConnectFailsAsync(ISnowflakeDbConnection connection, CancellationToken ct)
    {
        var exception = await Assert.ThrowsAnyAsync<Exception>(() => connection.OpenAsync(ct)).ConfigureAwait(false);
        if (BehaviorDifference.OldDriverOnly("BD#typed-exception-subclasses"))
            Assert.IsType<OldSnowflakeDbException>(exception);
        else
            Assert.IsType<NewSnowflakeAuthenticationException>(exception);
    }

    private static string[] ProxyHostAndPortSettings(WiremockClient proxy) =>
    [
        "useProxy=true",
        "proxyHost=localhost",
        $"proxyPort={proxy.HttpPort}",
    ];

    private ISnowflakeDbConnection CreateConnection(params string[] extraSettings)
    {
        var settings = new List<string>
        {
            "account=test_account",
            "user=test_user",
            "password=test_password",
            $"server_url=http://{UnresolvableHost}:{UnresolvablePort}",
            $"host={UnresolvableHost}",
            $"port={UnresolvablePort}",
            "scheme=http",
            "connection_timeout=10",
            "maxHttpRetries=0",
            "poolingEnabled=false",
        };
        settings.AddRange(extraSettings);
        return Fixture.Factory.Create(Output, string.Join(";", settings));
    }

    private static string NonProxyHostsSetting() =>
        BehaviorDifference.OldDriverOnly("BD#nonproxyhosts-host-and-suffix-only")
            ? $"nonProxyHosts=*{UnresolvableHost}*"
            : $"nonProxyHosts={UnresolvableHost}";

    private static async Task<IReadOnlyList<RecordedRequest>> LoginRequestsAsync(WiremockClient proxy, CancellationToken ct) =>
        (await E2EWiremock.GetRecordedRequestsAsync(proxy, ct).ConfigureAwait(false))
            .Where(request => request.Url.Contains(LoginUrlFragment, StringComparison.Ordinal))
            .ToList();

    private sealed class ProxyEnvironment : IDisposable
    {
        private readonly List<ProcessEnvironmentVariable> _variables = [];

        public ProxyEnvironment(params (string Name, string Value)[] variables)
        {
            foreach (var name in ProxyEnvironmentVariables)
                _variables.Add(ProcessEnvironmentVariable.Set(name, null));

            foreach (var (name, value) in variables)
                _variables.Add(ProcessEnvironmentVariable.Set(name, value));
        }

        public void Dispose()
        {
            for (var i = _variables.Count - 1; i >= 0; i--)
                _variables[i].Dispose();
        }
    }
}
