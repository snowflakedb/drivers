using System.Diagnostics.CodeAnalysis;
using Microsoft.Extensions.Logging.Abstractions;
using NSubstitute;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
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
        var validator = Validator(
            Checked("APPLICATION", new Rejecting(ApplicationFailure), Accepting.Instance),
            Checked("NOFAILURE", Accepting.Instance),
            Checked("USEPROXY", new Rejecting(other)));

        var failures = validator.RunValidators(_store);

        Assert.Equal([ApplicationFailure, other], failures);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EveryRejectingValidatorOfOneParamIsReported()
    {
        var other = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "other");
        var validator = Validator(Checked("APPLICATION", new Rejecting(ApplicationFailure), new Rejecting(other)));

        var failures = validator.RunValidators(_store);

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

        var failure = Assert.Single(DsnValidator.Instance.RunValidators(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal(message, Assert.Single(failure.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ZeroMaxPoolSizeIsBothOutOfRangeAndBelowDefaultMinimum()
    {
        _store.SetValue("maxPoolSize", "0");

        var failures = DsnValidator.Instance.RunValidators(_store);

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

        var failures = DsnValidator.Instance.RunValidators(_store);

        Assert.Equal(
            ["Invalid value of parameter MAXPOOLSIZE.", "Invalid value of parameter EXPIRATIONTIMEOUT."],
            failures.Select(failure => Assert.Single(failure.Args)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsPassesParsedValue()
    {
        var paramValidator = Substitute.For<IDsnParamValidator<int>>();
        paramValidator.TryValidate(default!, default!, default, out _).ReturnsForAnyArgs(true);
        var param = Checked("MYKEY", paramValidator);
        _store.SetValue("MYKEY", "7");

        Validator(param).RunValidators(_store);

        paramValidator.Received(1).TryValidate(
            Arg.Is<DsnParamContext>(context => context.ParamName == "MYKEY" && context.RawValue == null),
            _store,
            7,
            out Arg.Any<SnowflakeDriverException?>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsReportsUnparsedValueWithoutRunningValidators()
    {
        var paramValidator = Substitute.For<IDsnParamValidator<int>>();
        _store.SetValue("MYKEY", "seven");

        var failure = Assert.Single(Validator(Checked("MYKEY", paramValidator)).RunValidators(_store));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal("Invalid value of parameter MYKEY.", Assert.Single(failure.Args));
        paramValidator.DidNotReceiveWithAnyArgs().TryValidate(default!, default!, default, out _);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void RunValidatorsReportsEmptyValidatorFailureOnlyForParamWithoutValueOrDefault()
    {
        var failure = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "NODEFAULT");
        var noDefault = Text("NODEFAULT", null, failure);
        var withDefault = Text("WITHDEFAULT", "fallback", failure);
        var set = Text("SET", null, failure);
        _store.SetValue("SET", "value");

        var failures = new DsnValidator(new DsnParamsRegistry([noDefault, withDefault, set])).RunValidators(_store);

        Assert.Same(failure, Assert.Single(failures));
    }

    private static DsnParam<string> Text(string name, string? defaultValue, SnowflakeDriverException emptyFailure) =>
        new(name, DsnParamForwarding.Forwarded, [], [], [new RejectingEmpty<string>(emptyFailure)], defaultValue);

    private static DsnParam<int> Checked(string name, params IDsnParamValidator<int>[] validators) =>
        new(Name: name, Forwarding: DsnParamForwarding.Forwarded, WriteHandlers: [], ReadHandlers: [], Validators: validators, Default: 1);

    private static DsnValidator Validator(params DsnParam<int>[] dsnParams) => new(new DsnParamsRegistry(dsnParams));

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

        public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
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

        public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
    }

    private sealed class RejectingEmpty<T> : IDsnParamValidator<T>
    {
        private readonly SnowflakeDriverException _failure;

        public RejectingEmpty(SnowflakeDriverException failure) => _failure = failure;

        public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, T read, [NotNullWhen(false)] out SnowflakeDriverException? error)
        {
            error = null;
            return true;
        }

        public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error)
        {
            error = _failure;
            return false;
        }
    }
}
