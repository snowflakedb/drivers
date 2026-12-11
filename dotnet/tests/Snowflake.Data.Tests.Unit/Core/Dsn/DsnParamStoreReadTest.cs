using System.Diagnostics.CodeAnalysis;
using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Dsn.Handlers;
using Snowflake.Data.Core.Dsn.Validators;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.Unit.Core.Dsn;

[Trait("Category", "Unit")]
[Trait("Category", "Dsn")]
public sealed class DsnParamStoreReadTest
{
    private const int EmptyParameterUsesDefaultEventId = 2008;
    private const int ZeroTimeoutIsInfiniteEventId = 2009;
    private const int NegativeTimeoutIsInfiniteEventId = 2010;
    private const int TimeoutRaisedToMinimumEventId = 2011;

    private static readonly TimeSpan Fallback = TimeSpan.FromSeconds(42);
    private static readonly TimeSpan Minimum = TimeSpan.FromSeconds(300);

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly DsnParamStore _store;

    public DsnParamStoreReadTest()
    {
        _store = new DsnParamStore(_logger);
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, 42)]
    [InlineData("", 42)]
    [InlineData("7", 7)]
    public void ReadUsesDefaultForAbsentOrEmptyValue(string? raw, int seconds)
    {
        var param = Timeout(Fallback);
        if (raw is not null)
            _store.SetValue(param.Name, raw);

        var read = Read(param);

        Assert.Equal(TimeSpan.FromSeconds(seconds), read);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null, 0)]
    [InlineData("", 1)]
    [InlineData("7", 0)]
    public void OnlyEmptyValueFallingBackToDefaultIsLogged(string? raw, int warnings)
    {
        var param = Timeout(Fallback);
        if (raw is not null)
            _store.SetValue(param.Name, raw);

        Read(param);

        AssertLogged(EmptyParameterUsesDefaultEventId, warnings);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    public void AbsentOrEmptyValueWithoutDefaultIsNotReadAndNotLogged(string? raw)
    {
        var param = NoDefaultText();
        if (raw is not null)
            _store.SetValue(param.Name, raw);
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out var read, failures));

        Assert.Null(read);
        Assert.Empty(failures);
        AssertLogged(EmptyParameterUsesDefaultEventId, 0);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    public void AbsentOrEmptyValueWithoutDefaultIsRejectedByEmptyValidator(string? raw)
    {
        var failure = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "MYTEXT");
        var param = NoDefaultText(new RejectEmpty<string>(failure));
        if (raw is not null)
            _store.SetValue(param.Name, raw);
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out _, failures));

        Assert.Same(failure, Assert.Single(failures));
        Assert.Same(failure, Assert.Throws<SnowflakeDriverException>(() => _store.Read(param)));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EveryEmptyValidatorFailureIsReported()
    {
        var first = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "first");
        var second = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "second");
        var param = NoDefaultText(new RejectEmpty<string>(first), new RejectEmpty<string>(second));
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out _, failures));

        Assert.Equal([first, second], failures);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyValidatorIsNotRunForSetValue()
    {
        var param = NoDefaultText(new RejectEmpty<string>(new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "MYTEXT")));
        _store.SetValue(param.Name, "value");
        var failures = new List<SnowflakeDriverException>();

        Assert.True(_store.TryRead(param, out var read, failures));

        Assert.Equal("value", read);
        Assert.Empty(failures);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    public void EmptyValidatorIsNotRunWhenDefaultApplies(string? raw)
    {
        var failure = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "MYTIMEOUT");
        var param = Timeout(Fallback, validators: [new RejectEmpty<TimeSpan>(failure)]);
        if (raw is not null)
            _store.SetValue(param.Name, raw);
        var failures = new List<SnowflakeDriverException>();

        Assert.True(_store.TryRead(param, out var read, failures));

        Assert.Equal(Fallback, read);
        Assert.Empty(failures);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void EmptyValidatorIsNotRunAfterUnparsedValue()
    {
        var failure = new SnowflakeDriverException(SFError.MISSING_CONNECTION_PROPERTY, null, "MYTIMEOUT");
        var param = Timeout(Fallback, validators: [new RejectEmpty<TimeSpan>(failure)]);
        _store.SetValue(param.Name, "1h");
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out _, failures));

        var unparsed = Assert.Single(failures);
        Assert.NotSame(failure, unparsed);
        Assert.Equal("Invalid value of parameter MYTIMEOUT.", Assert.Single(unparsed.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadOfParamWithoutValueOrDefaultIsInternalError()
    {
        var param = NoDefaultText();

        var exception = Assert.Throws<SnowflakeDriverException>(() => _store.Read(param));

        Assert.Equal(SFError.INTERNAL_ERROR, exception.Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadHandlersRunInOrder()
    {
        var first = Substitute.For<IDsnParamReadHandler<TimeSpan>>();
        var second = Substitute.For<IDsnParamReadHandler<TimeSpan>>();
        first.OnRead(default!, default!, default).ReturnsForAnyArgs(Minimum);
        second.OnRead(default!, default!, default).ReturnsForAnyArgs(call => call.Arg<TimeSpan>());
        var param = Timeout(Fallback, [first, second]);

        var read = Read(param);

        Assert.Equal(Minimum, read);
        Received.InOrder(() =>
        {
            first.OnRead(
                Arg.Is<DsnParamContext>(context => context.ParamName == param.Name && context.Logger == _logger),
                _store,
                Fallback);
            second.OnRead(Arg.Any<DsnParamContext>(), _store, Minimum);
        });
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ValidatorsCheckValueAfterReadHandlersAndReadThrowsFirstFailure()
    {
        var param = Timeout(Fallback, [InfiniteUnlessPositive.Instance], [FiniteTimeout.Instance]);
        _store.SetValue(param.Name, "0");

        var exception = Assert.Throws<SnowflakeDriverException>(() => Read(param));

        Assert.Equal("MYTIMEOUT cannot be infinite.", Assert.Single(exception.Args));
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ReadThrowsFirstOfSeveralValidatorFailures()
    {
        var second = new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, "second");
        var param = Timeout(Fallback, [InfiniteUnlessPositive.Instance], [FiniteTimeout.Instance, new RejectWith(second)]);
        _store.SetValue(param.Name, "0");
        var failures = new List<SnowflakeDriverException>();

        var exception = Assert.Throws<SnowflakeDriverException>(() => Read(param));
        Assert.False(_store.TryRead(param, out _, failures));

        Assert.Equal("MYTIMEOUT cannot be infinite.", Assert.Single(exception.Args));
        Assert.Equal(2, failures.Count);
        Assert.Same(second, failures[1]);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void UnparsedValueIsInvalidAndSkipsHandlersAndValidators()
    {
        var handler = Substitute.For<IDsnParamReadHandler<TimeSpan>>();
        var validator = Substitute.For<IDsnParamValidator<TimeSpan>>();
        var param = Timeout(Fallback, [handler], [validator]);
        _store.SetValue(param.Name, "1h");
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out _, failures));

        var failure = Assert.Single(failures);
        Assert.Equal(SFError.INVALID_CONNECTION_STRING, failure.Error);
        Assert.Equal("Invalid value of parameter MYTIMEOUT.", Assert.Single(failure.Args));
        handler.DidNotReceiveWithAnyArgs().OnRead(default!, default!, default);
        validator.DidNotReceiveWithAnyArgs().TryValidate(default!, default!, default, out _);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData(null)]
    [InlineData("")]
    public void ReadHandlersRunWithNullWhenValueIsAbsentOrEmptyAndThereIsNoDefault(string? raw)
    {
        var handler = Substitute.For<IDsnParamReadHandler<string>>();
        handler.OnRead(default!, default!, default!).ReturnsForAnyArgs("from-handler");
        var param = NoDefaultText() with { ReadHandlers = [handler] };
        if (raw is not null)
            _store.SetValue(param.Name, raw);

        var read = _store.Read(param);

        Assert.Equal("from-handler", read);
        handler.Received(1).OnRead(Arg.Any<DsnParamContext>(), Arg.Any<IReadOnlyDsnParamStore>(), null!);
        AssertLogged(EmptyParameterUsesDefaultEventId, 0);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ParameterWithoutDefaultHasNoValueWhenReadHandlersReturnNull()
    {
        var handler = Substitute.For<IDsnParamReadHandler<string>>();
        handler.OnRead(default!, default!, default!).ReturnsForAnyArgs((string)null!);
        var param = NoDefaultText() with { ReadHandlers = [handler] };
        var failures = new List<SnowflakeDriverException>();

        Assert.False(_store.TryRead(param, out _, failures));

        Assert.Empty(failures);
        Assert.Equal(SFError.INTERNAL_ERROR, Assert.Throws<SnowflakeDriverException>(() => _store.Read(param)).Error);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullReturnedByFirstHandlerReachesSecondHandlerAndSecondValueIsRead()
    {
        var first = Substitute.For<IDsnParamReadHandler<long?>>();
        var second = Substitute.For<IDsnParamReadHandler<long?>>();
        first.OnRead(default!, default!, default).ReturnsForAnyArgs((long?)null);
        second.OnRead(default!, default!, default).ReturnsForAnyArgs(5L);
        var param = NoDefaultNumber(first, second);

        var found = _store.TryRead(param, out var read, []);

        Assert.True(found);
        Assert.Equal(5L, read);
        second.Received(1).OnRead(Arg.Any<DsnParamContext>(), _store, null);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void NullReturnedBySecondHandlerGivesNoValue()
    {
        var first = Substitute.For<IDsnParamReadHandler<long?>>();
        var second = Substitute.For<IDsnParamReadHandler<long?>>();
        first.OnRead(default!, default!, default).ReturnsForAnyArgs(5L);
        second.OnRead(default!, default!, default).ReturnsForAnyArgs((long?)null);
        var param = NoDefaultNumber(first, second);

        var found = _store.TryRead(param, out _, []);

        Assert.False(found);
        second.Received(1).OnRead(Arg.Any<DsnParamContext>(), _store, 5L);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InfiniteUnlessPositiveTurnsZeroIntoInfinite()
    {
        var read = ReadSet("0", InfiniteUnlessPositive.Instance);

        Assert.Equal(System.Threading.Timeout.InfiniteTimeSpan, read);
        AssertLogged(ZeroTimeoutIsInfiniteEventId, 1);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void InfiniteUnlessPositiveWarnsForNegative()
    {
        var read = ReadSet("-1", InfiniteUnlessPositive.Instance);

        Assert.Equal(System.Threading.Timeout.InfiniteTimeSpan, read);
        AssertLogged(NegativeTimeoutIsInfiniteEventId, 1);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("100", 300, 1)]
    [InlineData("300", 300, 0)]
    [InlineData("600", 600, 0)]
    [InlineData("0", 0, 0)]
    public void AtLeastRaisesPositiveValueBelowMinimum(string raw, int seconds, int warnings)
    {
        var read = ReadSet(raw, new AtLeast(Minimum));

        Assert.Equal(TimeSpan.FromSeconds(seconds), read);
        AssertLogged(TimeoutRaisedToMinimumEventId, warnings);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("0", -1)]
    [InlineData("100", 300)]
    [InlineData("-5", -1)]
    public void RetryTimeoutRaisesToMinimumAndReadsZeroAsInfinite(string raw, int seconds)
    {
        _store.SetValue("retry_timeout", raw);

        var read = _store.Read(DsnParamsRegistry.RetryTimeout);

        Assert.Equal(seconds < 0 ? System.Threading.Timeout.InfiniteTimeSpan : TimeSpan.FromSeconds(seconds), read);
    }

    private static DsnParam<string> NoDefaultText(params IDsnParamValidator<string>[] validators) =>
        new(
            Name: "MYTEXT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: [],
            Validators: validators,
            Default: null);

    private static DsnParam<long?> NoDefaultNumber(params IDsnParamReadHandler<long?>[] handlers) =>
        new(
            Name: "MYNUMBER",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: handlers,
            Validators: [],
            Default: null);

    private static DsnParam<TimeSpan> Timeout(
        TimeSpan defaultValue,
        IReadOnlyList<IDsnParamReadHandler<TimeSpan>>? handlers = null,
        IReadOnlyList<IDsnParamValidator<TimeSpan>>? validators = null) =>
        new(
            Name: "MYTIMEOUT",
            Forwarding: DsnParamForwarding.Forwarded,
            WriteHandlers: [],
            ReadHandlers: handlers ?? [],
            Validators: validators ?? [],
            Default: defaultValue);

    private TimeSpan Read(DsnParam<TimeSpan> param) => _store.Read(param);

    private TimeSpan ReadSet(string raw, IDsnParamReadHandler<TimeSpan> handler)
    {
        var param = Timeout(Fallback, [handler]);
        _store.SetValue(param.Name, raw);
        return Read(param);
    }

    private void AssertLogged(int eventId, int times) =>
        _logger.Received(times).Log(
            LogLevel.Warning,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());

    private sealed class RejectWith : IDsnParamValidator<TimeSpan>
    {
        private readonly SnowflakeDriverException _failure;

        public RejectWith(SnowflakeDriverException failure) => _failure = failure;

        public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, TimeSpan read, [NotNullWhen(false)] out SnowflakeDriverException? error)
        {
            error = _failure;
            return false;
        }

        public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
    }

    private sealed class RejectEmpty<T> : IDsnParamValidator<T>
    {
        private readonly SnowflakeDriverException _failure;

        public RejectEmpty(SnowflakeDriverException failure) => _failure = failure;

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
