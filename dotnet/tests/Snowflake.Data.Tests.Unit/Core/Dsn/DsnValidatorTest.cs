using System.Diagnostics.CodeAnalysis;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnValidatorTest
{
    private static readonly SnowflakeDriverException ApplicationFailure =
        new(SFError.INVALID_CONNECTION_PARAMETER_VALUE, null, "1bad", "APPLICATION");

    private readonly DsnParamStore _store = new(NullLogger.Instance);

    public DsnValidatorTest()
    {
        _store.SetValue("account", "myacc");
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsCollectsEveryFailureInTableOrder()
    {
        var other = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "PROXYHOST");
        var store = Store(Table(
            Checked("APPLICATION", new Rejecting(ApplicationFailure), Accepting.Instance),
            Checked("NOFAILURE", Accepting.Instance),
            Checked("USEPROXY", new Rejecting(other))));

        var failures = new DsnValidator().RunValidators(store);

        Assert.Equal([ApplicationFailure, other], failures);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EveryRejectingValidatorOfOneParamIsReported()
    {
        var other = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "other");
        var store = Store(Table(Checked("APPLICATION", new Rejecting(ApplicationFailure), new Rejecting(other))));

        var failures = new DsnValidator().RunValidators(store);

        Assert.Equal([ApplicationFailure, other], failures);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("changedSession", "recycle", "Invalid value of parameter CHANGEDSESSION.")]
    [InlineData("connection_timeout", "1h", "Invalid value of parameter CONNECTION_TIMEOUT.")]
    [InlineData("minPoolSize", "-1", "Invalid value of parameter MINPOOLSIZE.")]
    [InlineData("crl_validity_time", "-1", "Invalid value of parameter CRL_VALIDITY_TIME.")]
    [InlineData("crl_on_disk_cache_removal_delay", "-1", "Invalid value of parameter CRL_ON_DISK_CACHE_REMOVAL_DELAY.")]
    [InlineData("minPoolSize", "11", "MinPoolSize cannot be greater than MaxPoolSize.")]
    [InlineData("maxPoolSize", "1", "MinPoolSize cannot be greater than MaxPoolSize.")]
    public void DefaultTableRejectsInvalidPoolAndTimeoutValues(string key, string value, string message)
    {
        _store.SetValue(key, value);

        var failure = Assert.Single(new DsnValidator().RunValidators(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal(message, Assert.Single(failure.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroMaxPoolSizeIsBothOutOfRangeAndBelowDefaultMinimum()
    {
        _store.SetValue("maxPoolSize", "0");

        var failures = new DsnValidator().RunValidators(_store);

        Assert.Equal(
            ["Invalid value of parameter MAXPOOLSIZE.", "MinPoolSize cannot be greater than MaxPoolSize."],
            failures.Select(failure => Assert.Single(failure.Args)));
        Assert.All(failures, failure => Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void DistinctFailuresWithSameErrorCodeAreAllReported()
    {
        _store.SetValue("maxPoolSize", "abc");
        _store.SetValue("expirationTimeout", "1h");

        var failures = new DsnValidator().RunValidators(_store);

        Assert.Equal(
            ["Invalid value of parameter MAXPOOLSIZE.", "Invalid value of parameter EXPIRATIONTIMEOUT."],
            failures.Select(failure => Assert.Single(failure.Args)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsPassesParsedValue()
    {
        var paramValidator = Substitute.For<IDsnParamValidator<int>>();
        paramValidator.TryValidate(default!, default!, default, out _).ReturnsForAnyArgs(true);
        var store = Store(Table(Checked("MYKEY", paramValidator)), ("MYKEY", "7"));

        new DsnValidator().RunValidators(store);

        paramValidator.Received(1).TryValidate(
            Arg.Is<DsnParamContext>(context => context.ParamName == "MYKEY" && context.RawValue == null),
            store,
            7,
            out Arg.Any<SnowflakeDriverException?>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsReportsUnparsedValueWithoutRunningValidators()
    {
        var paramValidator = Substitute.For<IDsnParamValidator<int>>();
        var store = Store(Table(Checked("MYKEY", paramValidator)), ("MYKEY", "seven"));

        var failure = Assert.Single(new DsnValidator().RunValidators(store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal("Invalid value of parameter MYKEY.", Assert.Single(failure.Args));
        paramValidator.DidNotReceiveWithAnyArgs().TryValidate(default!, default!, default, out _);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsUsesTheTableOfTheStore()
    {
        var failure = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "custom");
        var store = Store(Table(Checked("MYKEY", new Rejecting(failure))), ("MYKEY", "1"));

        Assert.Same(failure, Assert.Single(new DsnValidator().RunValidators(store)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplicationDefaultIsNotCheckedAgainstTheFormat()
    {
        var application = Application("1bad");
        var store = new DsnParamStore(NullLogger.Instance, new DsnParamsRegistry([application]));
        store.SetValue(application.Name, "1bad");

        Assert.Empty(new DsnValidator().RunValidators(store));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ApplicationOtherThanTheDefaultIsCheckedAgainstTheFormat()
    {
        var application = Application("1bad");
        var store = new DsnParamStore(NullLogger.Instance, new DsnParamsRegistry([application]));
        store.SetValue(application.Name, "2bad");

        var failure = Assert.Single(new DsnValidator().RunValidators(store));

        Assert.Equal(SFError.INVALID_CONNECTION_PARAMETER_VALUE, failure.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void LookupOfAParamWithAnotherValueTypeFailsWithInternalError()
    {
        var store = new DsnParamStore(NullLogger.Instance, new DsnParamsRegistry([Checked("MYKEY", Accepting.Instance)]));

        var exception = Assert.Throws<SnowflakeDriverException>(() => store.Registry.Find<string>("MYKEY"));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    private static DsnParam<string> Application(string defaultValue) =>
        new(Name: DsnParamsRegistry.ApplicationParamName, Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: [new ApplicationName(defaultValue)], Default: defaultValue, Aliases: []) { Core = TestCoreParams.Named<string>(DsnParamsRegistry.ApplicationParamName) };

    private static DsnParamsRegistry Table(params DsnParam<int>[] dsnParams) => new(dsnParams);

    private static DsnParamStore Store(DsnParamsRegistry registry, params (string Key, string Value)[] values)
    {
        var store = new DsnParamStore(NullLogger.Instance, registry);
        foreach (var (key, value) in values)
            store.SetValue(key, value);

        return store;
    }

    private static DsnParam<int> Checked(string name, params IDsnParamValidator<int>[] validators) =>
        new(Name: name, Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: validators, Default: 1, Aliases: []) { Core = TestCoreParams.Named<int>(name) };

    private sealed class Accepting : IDsnParamValidator<int>
    {
        private Accepting()
        {
        }

        public static Accepting Instance { get; } = new();

        public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, int read, [NotNullWhen(false)] out SnowflakeDriverException? error)
        {
            error = null;
            return true;
        }
    }

    private sealed class Rejecting : IDsnParamValidator<int>
    {
        private readonly SnowflakeDriverException _failure;

        public Rejecting(SnowflakeDriverException failure) => _failure = failure;

        public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, int read, [NotNullWhen(false)] out SnowflakeDriverException? error)
        {
            error = _failure;
            return false;
        }
    }
}
