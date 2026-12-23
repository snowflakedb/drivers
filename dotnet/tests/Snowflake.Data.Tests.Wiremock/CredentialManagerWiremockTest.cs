extern alias OldDriver;
using System.Collections.Concurrent;
using System.Text.Json;
using System.Text.RegularExpressions;
using Snowflake.Data.Configuration;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E;
using Snowflake.Data.Tests.E2E.Fixtures;
using Snowflake.Data.Tests.Utilities;
using NewISnowflakeCredentialManager = Snowflake.Data.Client.ISnowflakeCredentialManager;
using NewSnowflakeCredentialManagerFactory = Snowflake.Data.Client.SnowflakeCredentialManagerFactory;
using OldISnowflakeCredentialManager = OldDriver::Snowflake.Data.Client.ISnowflakeCredentialManager;
using OldSnowflakeCredentialManagerFactory = OldDriver::Snowflake.Data.Client.SnowflakeCredentialManagerFactory;
using OldSnowflakeDbException = OldDriver::Snowflake.Data.Client.SnowflakeDbException;

namespace Snowflake.Data.Tests.Wiremock;

[CollectionDefinition(nameof(CredentialManagerWiremockTestCollection), DisableParallelization = true)]
public sealed class CredentialManagerWiremockTestCollection
{
}

[Collection(nameof(CredentialManagerWiremockTestCollection))]
[Trait("Category", "Wiremock")]
public sealed class CredentialManagerWiremockTest : E2ETestBase, IDisposable
{
    private const string MfaTokenMapping = "auth/mfa_login_success_with_mfa_token.json";
    private const string CachedTokenMapping = "auth/mfa_login_success_with_cached_token.json";
    private const string RejectedTokenMapping = "auth/mfa_login_cached_token_rejected.json";
    private const string RejectedCachedTokenUser = "wiremock_mfa_cached_token_rejected";
    private const string MfaTokenFromServer = "mock_mfa_token_from_server";
    private const string StaleMfaToken = "stale_mfa_token";
    private const string GetOperation = "Get";
    private const string SaveOperation = "Save";
    private const string RemoveOperation = "Remove";
    private const int RejectedMfaTokenErrorCode = 390120;
    private const int ConnectionFailureErrorCode = 270001;
    private const string ConnectionFailureSqlState = "08006";
    private const int ParallelOpens = 5;

    private static readonly Regex MfaCacheKey = new(
        @"^SnowflakeTokenCache\.v2\.MfaToken\.[0-9a-f]{64}$",
        RegexOptions.CultureInvariant | RegexOptions.Compiled);

    private static readonly Regex MfaCacheKeyInFile = new(
        @"SnowflakeTokenCache\.v2\.MfaToken\.[0-9a-f]{64}",
        RegexOptions.CultureInvariant | RegexOptions.Compiled);

    private readonly object _previousManager;

    public CredentialManagerWiremockTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output) =>
        _previousManager = CurrentManager();

    public void Dispose() => RestoreManager();

    [SnowflakeFact]
    public async Task ShouldSaveAndReplayTheMfaTokenWithACustomCredentialManagerAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await StartMfaAsync(cancellationToken).ConfigureAwait(false);
        var store = new RecordingStore();
        Install(store);
        var user = NewUser();

        OpenMfa(wiremock, user);
        var save = SingleSave(store);

        OpenMfa(wiremock, user);
        var cacheReads = store.Calls.Count(call => call.Operation == GetOperation && call.Key == save.Key);
        Assert.True(cacheReads >= 2);
        var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
        Assert.Single(bodies, LoginOmitsToken);
        Assert.Single(bodies, body => LoginSendsToken(body, MfaTokenFromServer));
    }

    [SnowflakeFact]
    public async Task ShouldReuseTheMfaTokenFromTheInMemoryCredentialManagerAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await StartMfaAsync(cancellationToken).ConfigureAwait(false);
        InstallInMemory();
        var user = NewUser();

        OpenMfa(wiremock, user);
        OpenMfa(wiremock, user);

        var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
        Assert.Single(bodies, LoginOmitsToken);
        Assert.Single(bodies, body => LoginSendsToken(body, MfaTokenFromServer));
    }

    [SnowflakeFact(SkipCondition.SkipOnWindows, "File credential manager is not supported on Windows.", RetriesCount.NoRetries)]
    public async Task ShouldReuseTheMfaTokenFromTheFileCredentialCacheAsync()
    {
        var directory = Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "sf-mfa-" + Guid.NewGuid().ToString("N"))).FullName;
        try
        {
            using var cacheDirectory = ProcessEnvironmentVariable.Set(EnvVars.TemporaryCredentialDir.Name, directory);
            var cancellationToken = TestContext.Current.CancellationToken;
            using var wiremock = await StartMfaAsync(cancellationToken).ConfigureAwait(false);
            InstallFile();
            var user = NewUser();

            OpenMfa(wiremock, user);

            var fileName = BehaviorDifference.OldDriverOnly("BD#credential-cache-file-format-and-locking")
                ? "credential_cache_v1.json"
                : "credential_cache_v2.json";
            var cacheFile = Path.Combine(directory, fileName);
            Assert.True(File.Exists(cacheFile));
            var text = File.ReadAllText(cacheFile);
            Assert.Matches(MfaCacheKeyInFile, text);
            Assert.Contains(MfaTokenFromServer, text, StringComparison.Ordinal);

            OpenMfa(wiremock, user);
            var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
            Assert.Single(bodies, LoginOmitsToken);
            Assert.Single(bodies, body => LoginSendsToken(body, MfaTokenFromServer));
        }
        finally
        {
            try
            {
                Directory.Delete(directory, recursive: true);
            }
            catch (IOException)
            {
            }
            catch (UnauthorizedAccessException)
            {
            }
        }
    }

    [SnowflakeFact]
    public async Task ShouldLoginWhenTheCustomCredentialManagerThrowsAsync()
    {
        Skip.OnOldDriver(
            "BD#credential-cache-errors-best-effort",
            "The old driver fails login when a custom credential manager throws.");

        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(cancellationToken, MfaTokenMapping).ConfigureAwait(false);
        var counter = new CallCounter();
        InstallThrowing(counter);

        OpenMfa(wiremock, NewUser());

        var get = Assert.Single(counter.Calls, call => call.Operation == GetOperation);
        Assert.Matches(MfaCacheKey, get.Key);
        var save = Assert.Single(counter.Calls, call => call.Operation == SaveOperation);
        Assert.Equal(get.Key, save.Key);
        Assert.Equal(MfaTokenFromServer, save.Token);
    }

    [SnowflakeFact]
    public async Task ShouldNotCallTheCredentialManagerWhenTemporaryCredentialStorageIsDisabledAsync()
    {
        Skip.OnOldDriver(
            "BD#mfa-token-cache-follows-client-store-temporary-credential",
            "The old driver caches an MFA token when client_store_temporary_credential is false.");

        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(cancellationToken, MfaTokenMapping).ConfigureAwait(false);
        var store = new RecordingStore();
        Install(store);

        OpenMfa(wiremock, NewUser(), storeTemporaryCredential: false);

        Assert.Empty(store.Calls);
    }

    [SnowflakeFact]
    public async Task ShouldOpenMfaConnectionsInParallelWithACustomCredentialManagerAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await StartMfaAsync(cancellationToken).ConfigureAwait(false);
        var store = new RecordingStore();
        Install(store);
        var user = NewUser();

        var opens = Enumerable.Range(0, ParallelOpens)
            .Select(_ => Task.Run(() => OpenMfa(wiremock, user, quiet: true), cancellationToken))
            .ToArray();
        await Task.WhenAll(opens).ConfigureAwait(false);

        var saves = store.Calls.Where(call => call.Operation == SaveOperation).ToList();
        Assert.NotEmpty(saves);
        Assert.All(saves, call =>
        {
            Assert.Matches(MfaCacheKey, call.Key);
            Assert.Equal(MfaTokenFromServer, call.Token);
        });
        Assert.DoesNotContain(store.Calls, call => call.Operation == RemoveOperation);

        var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
        var interactiveLogins = bodies.Count(LoginOmitsToken);
        var cachedTokenLogins = bodies.Count(body => LoginSendsToken(body, MfaTokenFromServer));
        if (BehaviorDifference.NewDriverOnly("BD#interactive-auth-prompts-serialized"))
        {
            Assert.True(interactiveLogins < ParallelOpens);
            Assert.True(cachedTokenLogins >= 1);
        }
    }

    [SnowflakeFact]
    public async Task ShouldRouteCredentialCallbacksToTheActiveManagerAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await StartMfaAsync(cancellationToken).ConfigureAwait(false);
        var id = Guid.NewGuid().ToString("N");
        var storeA = new RecordingStore();
        Install(storeA);

        OpenMfa(wiremock, "mfa" + id + "a");
        SingleSave(storeA);
        var callsOnA = storeA.Calls.Count;

        var storeB = new RecordingStore();
        Install(storeB);
        OpenMfa(wiremock, "mfa" + id + "b");

        Assert.Equal(callsOnA, storeA.Calls.Count);
        SingleSave(storeB);
        var callsOnB = storeB.Calls.Count;

        InstallInMemory();
        OpenMfa(wiremock, "mfa" + id + "c");

        Assert.Equal(callsOnA, storeA.Calls.Count);
        Assert.Equal(callsOnB, storeB.Calls.Count);
    }

    [SnowflakeFact]
    public async Task ShouldRemoveARejectedCachedMfaTokenAndRetryLoginAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(cancellationToken, MfaTokenMapping).ConfigureAwait(false);
        await wiremock.AddMappingAsync(RejectedTokenMapping, cancellationToken: cancellationToken).ConfigureAwait(false);

        var store = new RecordingStore(StaleMfaToken);
        Install(store);
        var user = RejectedCachedTokenUser;

        if (BehaviorDifference.NewDriverOnly("BD#mfa-cached-token-rejection-retries-login"))
        {
            OpenMfa(wiremock, user);
            var calls = store.Calls.ToList();
            var removeIndex = calls.FindIndex(call => call.Operation == RemoveOperation);
            var saveIndex = calls.FindIndex(call => call.Operation == SaveOperation);
            Assert.InRange(removeIndex, 0, saveIndex - 1);
            var removal = SingleRemoval(store);
            var save = SingleSave(store);
            Assert.Equal(removal.Key, save.Key);
            var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
            Assert.Single(bodies, body => LoginSendsToken(body, StaleMfaToken));
            Assert.Single(bodies, LoginOmitsToken);
            return;
        }

        var exception = Assert.Throws<OldSnowflakeDbException>(() => OpenMfa(wiremock, user));
        Assert.Equal(RejectedMfaTokenErrorCode, exception.ErrorCode);
        SingleRemoval(store);
        Assert.DoesNotContain(store.Calls, call => call.Operation == SaveOperation);
        var failedBodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
        Assert.Single(failedBodies, body => LoginSendsToken(body, StaleMfaToken));
    }

    [SnowflakeFact]
    public async Task ShouldRetryLoginWhenRemovingTheRejectedMfaTokenThrowsAsync()
    {
        var cancellationToken = TestContext.Current.CancellationToken;
        using var wiremock = await E2EWiremock.StartWithMappingsAsync(cancellationToken, MfaTokenMapping).ConfigureAwait(false);
        await wiremock.AddMappingAsync(RejectedTokenMapping, cancellationToken: cancellationToken).ConfigureAwait(false);

        var store = new RecordingStore(StaleMfaToken, throwOnRemove: true);
        Install(store);

        if (BehaviorDifference.NewDriverOnly("BD#mfa-cached-token-rejection-retries-login"))
        {
            OpenMfa(wiremock, RejectedCachedTokenUser);
            Assert.Single(store.Calls, call => call.Operation == GetOperation);
            Assert.Single(store.Calls, call => call.Operation == RemoveOperation);
            SingleSave(store);
            var bodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
            Assert.Single(bodies, body => LoginSendsToken(body, StaleMfaToken));
            Assert.Single(bodies, LoginOmitsToken);
            return;
        }

        var exception = Assert.Throws<OldSnowflakeDbException>(() => OpenMfa(wiremock, RejectedCachedTokenUser));
        Assert.Equal(ConnectionFailureSqlState, exception.SqlState);
        Assert.Equal(ConnectionFailureErrorCode, exception.ErrorCode);
        var removalFailure = Assert.IsType<InvalidOperationException>(exception.InnerException);
        Assert.Equal("credential manager failed", removalFailure.Message);
        Assert.Single(store.Calls, call => call.Operation == GetOperation);
        Assert.Single(store.Calls, call => call.Operation == RemoveOperation);
        Assert.DoesNotContain(store.Calls, call => call.Operation == SaveOperation);
        var failedBodies = await LoginBodiesAsync(wiremock, cancellationToken).ConfigureAwait(false);
        Assert.Single(failedBodies, body => LoginSendsToken(body, StaleMfaToken));
    }

    private static Task<WiremockClient> StartMfaAsync(CancellationToken cancellationToken) =>
        E2EWiremock.StartWithMappingsAsync(cancellationToken, MfaTokenMapping, CachedTokenMapping);

    private static string NewUser() => "mfa" + Guid.NewGuid().ToString("N");

    private static object CurrentManager() =>
        TestDriver.Current == TestDriver.Kind.Old
            ? OldSnowflakeCredentialManagerFactory.GetCredentialManager()
            : NewSnowflakeCredentialManagerFactory.GetCredentialManager();

    private static object Install(RecordingStore store)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
        {
            var oldManager = new OldRecordingManager(store);
            OldSnowflakeCredentialManagerFactory.SetCredentialManager(oldManager);
            return oldManager;
        }

        var newManager = new NewRecordingManager(store);
        NewSnowflakeCredentialManagerFactory.SetCredentialManager(newManager);
        return newManager;
    }

    private static void InstallInMemory()
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            OldSnowflakeCredentialManagerFactory.UseInMemoryCredentialManager();
        else
            NewSnowflakeCredentialManagerFactory.UseInMemoryCredentialManager();
    }

    private static void InstallFile()
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            OldSnowflakeCredentialManagerFactory.UseFileCredentialManager();
        else
            NewSnowflakeCredentialManagerFactory.UseFileCredentialManager();
    }

    private static void InstallThrowing(CallCounter counter)
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            OldSnowflakeCredentialManagerFactory.SetCredentialManager(new OldThrowingManager(counter));
        else
            NewSnowflakeCredentialManagerFactory.SetCredentialManager(new NewThrowingManager(counter));
    }

    private void RestoreManager()
    {
        if (TestDriver.Current == TestDriver.Kind.Old)
            OldSnowflakeCredentialManagerFactory.SetCredentialManager((OldISnowflakeCredentialManager)_previousManager);
        else
            NewSnowflakeCredentialManagerFactory.SetCredentialManager((NewISnowflakeCredentialManager)_previousManager);
    }

    private void OpenMfa(WiremockClient wiremock, string user, bool storeTemporaryCredential = true, bool quiet = false)
    {
        var port = wiremock.HttpPort;
        var settings = new List<string>
        {
            "account=acct" + user,
            "user=" + user,
            "password=test_password",
            $"server_url=http://localhost:{port}",
            "host=localhost",
            $"port={port}",
            "scheme=http",
            "authenticator=username_password_mfa",
            "poolingEnabled=false",
            storeTemporaryCredential
                ? "client_store_temporary_credential=true"
                : "client_store_temporary_credential=false",
        };

        using var connection = Fixture.Factory.Create(quiet ? null : Output, string.Join(";", settings));
        connection.Open();
        Assert.Equal(ConnectionState.Open, connection.State);
    }

    private static async Task<IReadOnlyList<string>> LoginBodiesAsync(WiremockClient wiremock, CancellationToken cancellationToken)
    {
        var requests = await E2EWiremock.GetRecordedRequestsAsync(wiremock, cancellationToken).ConfigureAwait(false);
        return requests
            .Where(request => request.Method == "POST" && request.Url.IndexOf("/session/v1/login-request", StringComparison.Ordinal) >= 0)
            .Select(request => request.Body)
            .ToList();
    }

    private static bool LoginSendsToken(string body, string token)
    {
        using var document = JsonDocument.Parse(body);
        if (!document.RootElement.TryGetProperty("data", out var data))
            return false;
        return data.TryGetProperty("TOKEN", out var property)
            && property.ValueKind == JsonValueKind.String
            && property.GetString() == token;
    }

    private static bool LoginOmitsToken(string body)
    {
        using var document = JsonDocument.Parse(body);
        if (!document.RootElement.TryGetProperty("data", out var data))
            return false;
        return !data.TryGetProperty("TOKEN", out var property)
            || property.ValueKind == JsonValueKind.Null
            || (property.ValueKind == JsonValueKind.String && string.IsNullOrEmpty(property.GetString()));
    }

    private static CredentialCall SingleSave(RecordingStore store)
    {
        var save = Assert.Single(store.Calls, call => call.Operation == SaveOperation);
        Assert.Matches(MfaCacheKey, save.Key);
        Assert.Equal(MfaTokenFromServer, save.Token);
        return save;
    }

    private static CredentialCall SingleRemoval(RecordingStore store)
    {
        var removal = Assert.Single(store.Calls, call => call.Operation == RemoveOperation);
        Assert.Matches(MfaCacheKey, removal.Key);
        return removal;
    }

    private readonly struct CredentialCall
    {
        public CredentialCall(string operation, string key, string? token)
        {
            Operation = operation;
            Key = key;
            Token = token;
        }

        public string Operation { get; }

        public string Key { get; }

        public string? Token { get; }
    }

    private sealed class RecordingStore
    {
        private readonly string? _seedToken;
        private readonly bool _throwOnRemove;
        private readonly ConcurrentQueue<CredentialCall> _calls = new();
        private readonly ConcurrentDictionary<string, string> _tokens = new();
        private readonly ConcurrentDictionary<string, byte> _removed = new();

        public RecordingStore(string? seedToken = null, bool throwOnRemove = false)
        {
            _seedToken = seedToken;
            _throwOnRemove = throwOnRemove;
        }

        public IReadOnlyList<CredentialCall> Calls => _calls.ToArray();

        public string Get(string key)
        {
            _calls.Enqueue(new CredentialCall(GetOperation, key, null));
            if (_tokens.TryGetValue(key, out var token))
                return token;
            if (_seedToken is not null && !_removed.ContainsKey(key) && MfaCacheKey.IsMatch(key))
                return _seedToken;
            return string.Empty;
        }

        public void Remove(string key)
        {
            _calls.Enqueue(new CredentialCall(RemoveOperation, key, null));
            if (_throwOnRemove)
                throw new InvalidOperationException("credential manager failed");
            _removed[key] = 0;
            _tokens.TryRemove(key, out _);
        }

        public void Save(string key, string token)
        {
            _calls.Enqueue(new CredentialCall(SaveOperation, key, token));
            _tokens[key] = token;
        }
    }

    private sealed class CallCounter
    {
        private readonly ConcurrentQueue<CredentialCall> _calls = new();

        public IReadOnlyList<CredentialCall> Calls => _calls.ToArray();

        public void Record(string operation, string key, string? token) =>
            _calls.Enqueue(new CredentialCall(operation, key, token));
    }

    private sealed class NewRecordingManager : NewISnowflakeCredentialManager
    {
        private readonly RecordingStore _store;

        public NewRecordingManager(RecordingStore store) => _store = store;

        public string GetCredentials(string key) => _store.Get(key);

        public void RemoveCredentials(string key) => _store.Remove(key);

        public void SaveCredentials(string key, string token) => _store.Save(key, token);
    }

    private sealed class OldRecordingManager : OldISnowflakeCredentialManager
    {
        private readonly RecordingStore _store;

        public OldRecordingManager(RecordingStore store) => _store = store;

        public string GetCredentials(string key) => _store.Get(key);

        public void RemoveCredentials(string key) => _store.Remove(key);

        public void SaveCredentials(string key, string token) => _store.Save(key, token);
    }

    private sealed class NewThrowingManager : NewISnowflakeCredentialManager
    {
        private readonly CallCounter _counter;

        public NewThrowingManager(CallCounter counter) => _counter = counter;

        public string GetCredentials(string key)
        {
            _counter.Record(GetOperation, key, null);
            throw new InvalidOperationException("credential manager failed");
        }

        public void RemoveCredentials(string key)
        {
            _counter.Record(RemoveOperation, key, null);
            throw new InvalidOperationException("credential manager failed");
        }

        public void SaveCredentials(string key, string token)
        {
            _counter.Record(SaveOperation, key, token);
            throw new InvalidOperationException("credential manager failed");
        }
    }

    private sealed class OldThrowingManager : OldISnowflakeCredentialManager
    {
        private readonly CallCounter _counter;

        public OldThrowingManager(CallCounter counter) => _counter = counter;

        public string GetCredentials(string key)
        {
            _counter.Record(GetOperation, key, null);
            throw new InvalidOperationException("credential manager failed");
        }

        public void RemoveCredentials(string key)
        {
            _counter.Record(RemoveOperation, key, null);
            throw new InvalidOperationException("credential manager failed");
        }

        public void SaveCredentials(string key, string token)
        {
            _counter.Record(SaveOperation, key, token);
            throw new InvalidOperationException("credential manager failed");
        }
    }
}
