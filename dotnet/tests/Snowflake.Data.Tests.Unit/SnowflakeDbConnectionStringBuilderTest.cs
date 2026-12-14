using NSubstitute;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class SnowflakeDbConnectionStringBuilderTest
{
    private readonly IDsnHandler _handler = Substitute.For<IDsnHandler>();

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void SettingValueWritesItAndAppliesHandlersAfterwards()
    {
        var builder = Builder();
        _handler.When(processor => processor.ApplyHandlers("DB", Arg.Any<IDsnParamStore>()))
            .Do(call => Assert.Equal("x", StoredValue(call.Arg<IDsnParamStore>(), "DB")));

        builder["DB"] = "x";

        _handler.Received(1).ApplyHandlers("DB", Arg.Any<IDsnParamStore>());
        Assert.Equal("x", builder["DB"]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RemovingKeyRunsNoHandlers()
    {
        var builder = Builder();
        builder["mykey"] = "1";
        _handler.ClearReceivedCalls();

        var removed = builder.Remove("MyKey");

        Assert.True(removed);
        Assert.False(builder.Remove("MyKey"));
        _handler.DidNotReceive().ApplyHandlers(Arg.Any<string>(), Arg.Any<IDsnParamStore>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ChangingAccountNeverLeavesHostBehind()
    {
        var builder = new SnowflakeDbConnectionStringBuilder();

        builder["account"] = "a.us-east-1";
        builder["account"] = "c";
        builder.Remove("account");

        Assert.False(builder.ContainsKey("host"));
        Assert.False(builder.ContainsKey("account"));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlerWritesAndRemovalsReachBuilder()
    {
        var builder = Builder();
        builder["other"] = "o";
        _handler.When(processor => processor.ApplyHandlers("a", Arg.Any<IDsnParamStore>())).Do(call =>
        {
            var store = call.Arg<IDsnParamStore>();
            store.SetValue("a", "normalized");
            store.SetValue("derived", "d");
            store.RemoveKey("OTHER");
        });

        builder["a"] = " raw ";

        Assert.Equal("normalized", builder["a"]);
        Assert.Equal("d", builder["derived"]);
        Assert.False(builder.ContainsKey("other"));
        Assert.Equal(2, builder.Count);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlersReadNonStringValueAsText()
    {
        var builder = Builder();
        string? seen = null;
        _handler.When(processor => processor.ApplyHandlers("port", Arg.Any<IDsnParamStore>()))
            .Do(call => seen = StoredValue(call.Arg<IDsnParamStore>(), "PORT"));

        builder["port"] = 443;

        Assert.Equal("443", seen);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void AssigningConnectionStringReplacesKeysHandlersSee()
    {
        var builder = Builder();
        builder.ConnectionString = "a=1;b=2";
        IDsnParamStore? store = null;
        _handler.When(processor => processor.ApplyHandlers("c", Arg.Any<IDsnParamStore>()))
            .Do(call => store = call.Arg<IDsnParamStore>());

        builder.ConnectionString = "c=3";

        Assert.NotNull(store);
        Assert.Equal("c", Assert.Single(store.Keys), StringComparer.OrdinalIgnoreCase);
        Assert.Equal("c=3", builder.ConnectionString);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ClearedKeysAreNotSeenByLaterHandlers()
    {
        var builder = Builder();
        builder["a"] = "1";
        builder.Clear();
        IDsnParamStore? store = null;
        _handler.When(processor => processor.ApplyHandlers("b", Arg.Any<IDsnParamStore>()))
            .Do(call => store = call.Arg<IDsnParamStore>());

        builder["b"] = "2";

        Assert.NotNull(store);
        Assert.Equal("b", Assert.Single(store.Keys), StringComparer.OrdinalIgnoreCase);
        Assert.Equal("b=2", builder.ConnectionString);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HandlersSeeValuesWrittenThroughBaseMethods()
    {
        var builder = Builder();
        string? seen = null;
        _handler.When(processor => processor.ApplyHandlers("b", Arg.Any<IDsnParamStore>()))
            .Do(call => seen = StoredValue(call.Arg<IDsnParamStore>(), "A"));

        builder.Add("a", "1");
        builder["b"] = "2";

        Assert.Equal("1", seen);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void PublicConstructorNormalizesValuesWithDefaultTable()
    {
        var builder = new SnowflakeDbConnectionStringBuilder();

        builder["DISABLE_SAML_URL_CHECK"] = " true ";
        builder["DB"] = "\"MyDb\"";

        Assert.Equal("true", builder["DISABLE_SAML_URL_CHECK"]);
        Assert.Equal("\"MyDb\"", builder["DB"]);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("proxy_host", "PROXYHOST")]
    [InlineData("database", "DB")]
    [InlineData("private_key_password", "PRIVATE_KEY_PWD")]
    public void KeyWrittenUnderAliasIsStoredUnderParameterName(string alias, string name)
    {
        var builder = new SnowflakeDbConnectionStringBuilder();

        builder[alias] = "x";

        Assert.Equal("x", builder[name]);
        Assert.Equal(name, Assert.Single(builder.Keys.Cast<string>()), StringComparer.OrdinalIgnoreCase);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void KeyWrittenUnderAliasReplacesValueWrittenUnderParameterName()
    {
        var builder = new SnowflakeDbConnectionStringBuilder { ["PROXYHOST"] = "a.snowflake.com" };

        builder["proxy_host"] = "b.snowflake.com";

        Assert.Equal("b.snowflake.com", builder["PROXYHOST"]);
        Assert.Equal("PROXYHOST", Assert.Single(builder.Keys.Cast<string>()), StringComparer.OrdinalIgnoreCase);
    }

    private static string? StoredValue(IDsnParamStore store, string key) =>
        store.TryGetValue(key, out var value) ? value : null;

    private SnowflakeDbConnectionStringBuilder Builder() => new(_handler);
}
