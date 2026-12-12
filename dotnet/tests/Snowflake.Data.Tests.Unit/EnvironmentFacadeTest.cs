using System.Globalization;
using Microsoft.Extensions.Logging;
using NSubstitute;
using Snowflake.Data.Configuration;

namespace Snowflake.Data.Tests.Unit;

[CollectionDefinition(nameof(EnvironmentFacadeTestFixture), DisableParallelization = true)]
public sealed class EnvironmentFacadeTestFixture;

[Collection(nameof(EnvironmentFacadeTestFixture))]
[Trait("Category", "Unit")]
public sealed class EnvironmentFacadeTest : IDisposable
{
    private const string TestEnvVar = "SF_TEST_ENV_FACADE_UNIT_TEST";
    private const int EnvironmentVariableUnsetUsesDefaultEventId = 3001;
    private const int EnvironmentVariableReadFailedUsesDefaultEventId = 3002;
    private const int EnvironmentVariableUnparsedUsesDefaultEventId = 3003;
    private const int ExecutionDirectoryUnknownEventId = 3004;

    private static readonly EnvVar<TimeSpan> TimeSpanVar = new(TestEnvVar, TimeSpan.FromSeconds(42), EnvVarParseMode.FromSeconds);
    private static readonly EnvVar<int> IntVar = new(TestEnvVar, 99);
    private static readonly EnvVar<int?> NullableIntVar = new(TestEnvVar, null);
    private static readonly EnvVar<int?> NullableIntVarWithDefault = new(TestEnvVar, 99);
    private static readonly EnvVar<bool> BoolVar = new(TestEnvVar, false);
    private static readonly EnvVar<bool> PresenceVar = new(TestEnvVar, false, EnvVarParseMode.Presence);
    private static readonly EnvVar<bool> TrueOrOneVar = new(TestEnvVar, false, EnvVarParseMode.TrueOrOne);
    private static readonly EnvVar<bool> BoolTokenVar = new(TestEnvVar, false, EnvVarParseMode.BoolToken);
    private static readonly EnvVar<bool> BoolTokenVarDefaultTrue = new(TestEnvVar, true, EnvVarParseMode.BoolToken);
    private static readonly EnvVar<long?> NullableLongVar = new(TestEnvVar, null);
    private static readonly EnvVar<string?> StringVar = new(TestEnvVar, "default_val");

    private readonly ILogger _logger = Substitute.For<ILogger>();
    private readonly EnvironmentFacade _facade = new();

    public void Dispose() => Environment.SetEnvironmentVariable(TestEnvVar, null);

    [SnowflakeTheory]
    [InlineData("1", 1)]
    [InlineData("0", 0)]
    [InlineData("-1", -1)]
    [InlineData("60", 60)]
    [InlineData("180", 180)]
    [InlineData("3600", 3600)]
    [InlineData(null, 42)]
    [InlineData("", 42)]
    [InlineData("  ", 42)]
    [InlineData("abc", 42)]
    [InlineData("3.5", 42)]
    [InlineData("99999999999999", 42)]
    public void TestGetTimeSpan(string? envValue, int expectedSeconds)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetTimeSpan(TimeSpanVar);

        Assert.Equal(TimeSpan.FromSeconds(expectedSeconds), result);
    }

    [SnowflakeFact]
    public void TestGetTimeSpanWhenParseModeIsDefault()
    {
        var varWithDefaultMode = new EnvVar<TimeSpan>(TestEnvVar, TimeSpan.FromMinutes(5));
        Environment.SetEnvironmentVariable(TestEnvVar, "02:01:03");

        var result = _facade.GetTimeSpan(varWithDefaultMode);

        var expected = new TimeSpan(0, 2, 1, 3);
        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("  ")]
    [InlineData("abc")]
    [InlineData("1:2:3:4:5")]
    public void TestGetTimeSpanReturnsDefaultWhenParseModeIsDefaultAndValueIsUnsetOrInvalid(string? envValue)
    {
        var varWithDefaultMode = new EnvVar<TimeSpan>(TestEnvVar, TimeSpan.FromMinutes(5));
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetTimeSpan(varWithDefaultMode);

        Assert.Equal(TimeSpan.FromMinutes(5), result);
    }

    [SnowflakeFact]
    public void TestGetTimeSpanReturnsDefaultForUnknownParseMode()
    {
        var unknownMode = new EnvVar<TimeSpan>(TestEnvVar, TimeSpan.FromMinutes(5), (EnvVarParseMode)99);
        Environment.SetEnvironmentVariable(TestEnvVar, "60");

        var result = _facade.GetTimeSpan(unknownMode);

        Assert.Equal(TimeSpan.FromMinutes(5), result);
    }

    [SnowflakeFact]
    public void TestEachNameKeepsItsOwnCachedValue()
    {
        const string otherName = TestEnvVar + "_OTHER";
        var otherVar = new EnvVar<int>(otherName, 99);
        try
        {
            Environment.SetEnvironmentVariable(TestEnvVar, "1");
            Environment.SetEnvironmentVariable(otherName, "2");
            _facade.GetInt(IntVar);
            _facade.GetInt(otherVar);
            Environment.SetEnvironmentVariable(TestEnvVar, "10");
            Environment.SetEnvironmentVariable(otherName, "20");

            var first = _facade.GetInt(IntVar);
            var second = _facade.GetInt(otherVar);

            Assert.Equal(1, first);
            Assert.Equal(2, second);
        }
        finally
        {
            Environment.SetEnvironmentVariable(otherName, null);
        }
    }

    [SnowflakeFact]
    public void TestSameNameWithDifferentTypesIsCachedSeparately()
    {
        Environment.SetEnvironmentVariable(TestEnvVar, "7");

        var asInt = _facade.GetInt(IntVar);
        var asString = _facade.GetString(StringVar);
        var asNullableInt = _facade.GetNullableInt(NullableIntVar);

        Assert.Equal(7, asInt);
        Assert.Equal("7", asString);
        Assert.Equal(7, asNullableInt);
    }

    [SnowflakeFact]
    public void TestSameNameAndTypeWithDifferentParseModesIsCachedSeparately()
    {
        var defaultMode = new EnvVar<TimeSpan>(TestEnvVar, TimeSpan.Zero);
        var fromSeconds = new EnvVar<TimeSpan>(TestEnvVar, TimeSpan.Zero, EnvVarParseMode.FromSeconds);
        Environment.SetEnvironmentVariable(TestEnvVar, "90");

        var parsedAsDefault = _facade.GetTimeSpan(defaultMode);
        var parsedFromSeconds = _facade.GetTimeSpan(fromSeconds);

        Assert.Equal(TimeSpan.FromDays(90), parsedAsDefault);
        Assert.Equal(TimeSpan.FromSeconds(90), parsedFromSeconds);
    }

    [SnowflakeFact]
    public void TestThrowingReadGivesDefaultAndLogsError()
    {
        var failure = new InvalidOperationException("boom");
        var facade = FacadeWith(_ => throw failure);

        var result = facade.GetInt(IntVar);

        Assert.Equal(99, result);
        _logger.Received(1).Log(
            LogLevel.Error,
            Arg.Is<EventId>(id => id.Id == EnvironmentVariableReadFailedUsesDefaultEventId),
            Arg.Any<Arg.AnyType>(),
            failure,
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
    }

    [SnowflakeFact]
    public void TestThrowingReadIsCachedAsDefault()
    {
        var reads = 0;
        var facade = FacadeWith(_ =>
        {
            reads++;
            throw new InvalidOperationException("boom");
        });

        facade.GetInt(IntVar);
        facade.GetInt(IntVar);

        Assert.Equal(1, reads);
    }

    [SnowflakeTheory]
    [InlineData(null)]
    [InlineData("")]
    public void TestUnsetVariableLogsDebugOnly(string? value)
    {
        var facade = FacadeWith(_ => value);

        facade.GetInt(IntVar);

        AssertLogged(LogLevel.Debug, EnvironmentVariableUnsetUsesDefaultEventId, times: 1);
        AssertLogged(LogLevel.Warning, EnvironmentVariableUnparsedUsesDefaultEventId, times: 0);
        AssertLogged(LogLevel.Error, EnvironmentVariableReadFailedUsesDefaultEventId, times: 0);
    }

    [SnowflakeFact]
    public void TestUnparsableVariableLogsWarningOnly()
    {
        var facade = FacadeWith(_ => "abc");

        facade.GetInt(IntVar);

        AssertLogged(LogLevel.Warning, EnvironmentVariableUnparsedUsesDefaultEventId, times: 1);
        AssertLogged(LogLevel.Debug, EnvironmentVariableUnsetUsesDefaultEventId, times: 0);
        AssertLogged(LogLevel.Error, EnvironmentVariableReadFailedUsesDefaultEventId, times: 0);
    }

    [SnowflakeFact]
    public void TestParsableVariableLogsNothing()
    {
        var facade = FacadeWith(_ => "5");

        facade.GetInt(IntVar);

        Assert.DoesNotContain(_logger.ReceivedCalls(), call => call.GetMethodInfo().Name == nameof(ILogger.Log));
    }

    [SnowflakeTheory]
    [InlineData(Environment.SpecialFolder.ApplicationData)]
    [InlineData(Environment.SpecialFolder.UserProfile)]
    public void TestGetFolderPathReturnsSpecialFolder(Environment.SpecialFolder folder)
    {
        Assert.Equal(Environment.GetFolderPath(folder), _facade.GetFolderPath(folder));
    }

    [SnowflakeFact]
    public void TestTryGetExecutionDirectoryReturnsDirectoryOfExecutable()
    {
        var directory = Path.Combine("a", "b");
        var facade = FacadeWith(_ => null, Path.Combine(directory, "exe"));

        var found = facade.TryGetExecutionDirectory(out var executionDirectory);

        Assert.True(found);
        Assert.Equal(directory, executionDirectory);
        AssertLogged(LogLevel.Warning, ExecutionDirectoryUnknownEventId, times: 0);
    }

    [SnowflakeTheory]
    [InlineData("")]
    [InlineData("exe")]
    public void TestTryGetExecutionDirectoryFailsAndLogsWhenExecutableHasNoDirectory(string executable)
    {
        var facade = FacadeWith(_ => null, executable);

        var found = facade.TryGetExecutionDirectory(out var executionDirectory);

        Assert.False(found);
        Assert.True(string.IsNullOrEmpty(executionDirectory));
        AssertLogged(LogLevel.Warning, ExecutionDirectoryUnknownEventId, times: 1);
    }

    [SnowflakeFact]
    public void TestGetIntIgnoresCurrentCulture()
    {
        var previous = CultureInfo.CurrentCulture;
        try
        {
            var culture = (CultureInfo)CultureInfo.InvariantCulture.Clone();
            culture.NumberFormat.NegativeSign = "\u2212";
            CultureInfo.CurrentCulture = culture;
            Environment.SetEnvironmentVariable(TestEnvVar, "\u22121");

            var result = _facade.GetInt(IntVar);

            Assert.Equal(99, result);

            Environment.SetEnvironmentVariable(TestEnvVar, "-1");

            Assert.Equal(-1, new EnvironmentFacade().GetInt(IntVar));
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    [SnowflakeTheory]
    [InlineData("7", 7)]
    [InlineData("0", 0)]
    [InlineData("-5", -5)]
    [InlineData("2147483647", int.MaxValue)]
    [InlineData(null, 99)]
    [InlineData("", 99)]
    [InlineData("  ", 99)]
    [InlineData("xyz", 99)]
    [InlineData("3.5", 99)]
    [InlineData("99999999999999", 99)]
    public void TestGetInt(string? envValue, int expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetInt(IntVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData("7", 7)]
    [InlineData("0", 0)]
    [InlineData("-5", -5)]
    [InlineData("2147483647", int.MaxValue)]
    [InlineData("-2147483648", int.MinValue)]
    public void TestGetNullableIntReturnsParsedValue(string envValue, int expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetNullableInt(NullableIntVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData("7", 7L)]
    [InlineData("-5", -5L)]
    [InlineData("99999999999999", 99999999999999L)]
    [InlineData("9223372036854775807", long.MaxValue)]
    public void TestGetNullableLongReturnsParsedValue(string envValue, long expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetNullableLong(NullableLongVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("xyz")]
    [InlineData("3.5")]
    [InlineData("9223372036854775808")]
    public void TestGetNullableLongReturnsNullWhenUnsetOrInvalid(string? envValue)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetNullableLong(NullableLongVar);

        Assert.Null(result);
    }

    [SnowflakeTheory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("  ")]
    [InlineData("xyz")]
    [InlineData("3.5")]
    [InlineData("99999999999999")]
    public void TestGetNullableIntReturnsNullWhenUnsetOrInvalid(string? envValue)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetNullableInt(NullableIntVar);

        Assert.Null(result);
    }

    [SnowflakeTheory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("xyz")]
    [InlineData("99999999999999")]
    public void TestGetNullableIntReturnsNonNullDefaultWhenUnsetOrInvalid(string? envValue)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetNullableInt(NullableIntVarWithDefault);

        Assert.Equal(99, result);
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("True", true)]
    [InlineData("TRUE", true)]
    [InlineData(" true ", true)]
    [InlineData(" false ", false)]
    [InlineData("false", false)]
    [InlineData("False", false)]
    [InlineData(null, false)]
    [InlineData("", false)]
    [InlineData("  ", false)]
    [InlineData("yes", false)]
    [InlineData("1", true)]
    [InlineData(" 1 ", true)]
    [InlineData("0", false)]
    [InlineData("on", false)]
    [InlineData("01", false)]
    public void TestGetBool(string? envValue, bool expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetBool(BoolVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("false", true)]
    [InlineData("0", true)]
    [InlineData("anything", true)]
    [InlineData("  ", true)]
    [InlineData(null, false)]
    public void TestGetBoolWhenParseModeIsPresence(string? envValue, bool expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetBool(PresenceVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("TRUE", true)]
    [InlineData("True", true)]
    [InlineData("1", true)]
    [InlineData(" true ", false)]
    [InlineData(" 1 ", false)]
    [InlineData("yes", false)]
    [InlineData("on", false)]
    [InlineData("false", false)]
    [InlineData("0", false)]
    [InlineData("", false)]
    [InlineData(null, false)]
    public void TestGetBoolWhenParseModeIsTrueOrOne(string? envValue, bool expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetBool(TrueOrOneVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData("true", true)]
    [InlineData("TRUE", true)]
    [InlineData("1", true)]
    [InlineData("yes", true)]
    [InlineData("Yes", true)]
    [InlineData("on", true)]
    [InlineData("ON", true)]
    [InlineData("false", false)]
    [InlineData("FALSE", false)]
    [InlineData("0", false)]
    [InlineData("no", false)]
    [InlineData("No", false)]
    [InlineData("off", false)]
    [InlineData("OFF", false)]
    public void TestGetBoolWhenParseModeIsBoolToken(string envValue, bool expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetBool(BoolTokenVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeTheory]
    [InlineData(" true ")]
    [InlineData(" no ")]
    [InlineData("trueish")]
    [InlineData("y")]
    [InlineData("n")]
    [InlineData("auto")]
    public void TestGetBoolReturnsDefaultWhenParseModeIsBoolTokenAndValueIsNotToken(string envValue)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetBool(BoolTokenVarDefaultTrue);

        Assert.True(result);
    }

    [SnowflakeFact]
    public void TestGetBoolWhenParseModeIsPresenceAndValueIsEmpty()
    {
        var facade = new EnvironmentFacade(_logger, _ => string.Empty, () => ["app"]);

        var result = facade.GetBool(PresenceVar);

        Assert.True(result);
    }

    [SnowflakeTheory]
    [InlineData("hello", "hello")]
    [InlineData("  spaces  ", "  spaces  ")]
    [InlineData("   ", "   ")]
    [InlineData("/some/path", "/some/path")]
    [InlineData(null, "default_val")]
    [InlineData("", "default_val")]
    public void TestGetString(string? envValue, string expected)
    {
        Environment.SetEnvironmentVariable(TestEnvVar, envValue);

        var result = _facade.GetString(StringVar);

        Assert.Equal(expected, result);
    }

    [SnowflakeFact]
    public void TestValueIsCachedAfterFirstRead()
    {
        Environment.SetEnvironmentVariable(TestEnvVar, "1");
        var first = _facade.GetNullableInt(NullableIntVar);
        Environment.SetEnvironmentVariable(TestEnvVar, "2");

        var second = _facade.GetNullableInt(NullableIntVar);

        Assert.Equal(1, first);
        Assert.Equal(1, second);
    }

    [SnowflakeFact]
    public void TestDefaultIsCachedWhenFirstReadFindsNoValue()
    {
        Environment.SetEnvironmentVariable(TestEnvVar, null);
        var first = _facade.GetInt(IntVar);
        Environment.SetEnvironmentVariable(TestEnvVar, "5");

        var second = _facade.GetInt(IntVar);

        Assert.Equal(99, first);
        Assert.Equal(99, second);
    }

    private EnvironmentFacade FacadeWith(Func<string, string?> readVariable, string executable = "exe")
    {
        _logger.IsEnabled(Arg.Any<LogLevel>()).Returns(true);
        return new EnvironmentFacade(_logger, readVariable, () => [executable]);
    }

    private void AssertLogged(LogLevel level, int eventId, int times) =>
        _logger.Received(times).Log(
            level,
            Arg.Is<EventId>(id => id.Id == eventId),
            Arg.Any<Arg.AnyType>(),
            Arg.Any<Exception?>(),
            Arg.Any<Func<Arg.AnyType, Exception?, string>>());
}
