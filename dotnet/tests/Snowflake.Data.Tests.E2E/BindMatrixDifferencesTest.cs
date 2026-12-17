using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.E2E.Fixtures;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Bind matrix cells whose outcome differs between the drivers. Each test states both outcomes.
/// </summary>
public sealed class BindMatrixDifferencesTest : BindMatrixTestBase
{
    public BindMatrixDifferencesTest(E2EITFixture fixture, ITestOutputHelper output)
        : base(fixture, output)
    {
    }

    // Scenario: A TimeSpan bound to a TIME or VARCHAR column is stored as the time of day only by the new driver
    [SnowflakeTheory]
    [InlineData("TIME", "TIME(6)", "TimeSpan → Time")]
    [InlineData("TIME", "TIME(6)", "TimeSpan, no DbType")]
    [InlineData("VARCHAR", "VARCHAR", "TimeSpan → Time")]
    [InlineData("VARCHAR", "VARCHAR", "TimeSpan, no DbType")]
    public async Task ShouldStoreTimeSpanAsTimeOfDayOnlyOnNewDriverAsync(string literalKind, string columnType, string bindCase)
    {
        // Given a column and a TimeSpan parameter
        // When the parameter is bound and inserted
        // Then the new driver stores the time of day and the old driver rejects the insert
        var expected = BehaviorDifference.NewDriverOnly("BD#time-parameter-accepts-time-span")
            ? "12:34:56"
            : Rejected;
        await AssertBindOutcomeAsync(literalKind, columnType, bindCase, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: A char array bound to a VARCHAR column is stored as its characters only by the new driver
    [SnowflakeTheory]
    [InlineData("char[] → String")]
    [InlineData("char[], no DbType")]
    public async Task ShouldStoreCharArrayAsCharactersInTextOnNewDriverAsync(string bindCase)
    {
        // Given a VARCHAR column and a char array parameter
        // When the parameter is bound and inserted
        // Then the new driver stores the characters and the old driver stores the array type name
        var expected = BehaviorDifference.NewDriverOnly("BD#char-array-parameter-binds-its-characters")
            ? "ab"
            : "System.Char[]";
        await AssertBindOutcomeAsync("VARCHAR", "VARCHAR", bindCase, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: A char array bound to a BINARY column is accepted only by the new driver
    [SnowflakeTheory]
    [InlineData("char[] → String")]
    [InlineData("char[], no DbType")]
    public async Task ShouldStoreCharArrayAsHexTextInBinaryOnNewDriverAsync(string bindCase)
    {
        // Given a BINARY column and a char array parameter holding hex digits
        // When the parameter is bound and inserted
        // Then the new driver stores the bytes and the old driver rejects the insert
        var expected = BehaviorDifference.NewDriverOnly("BD#char-array-parameter-binds-its-characters")
            ? "AB"
            : Rejected;
        await AssertBindOutcomeAsync("BINARY", "BINARY", bindCase, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }

    // Scenario: A value without a text form bound as a string is stored as its type name only by the old driver
    [SnowflakeTheory]
    [InlineData("byte[] → String", "System.Byte[]")]
    [InlineData("object → String", "System.Object")]
    public async Task ShouldRejectValueWithoutTextFormInTextOnNewDriverAsync(string bindCase, string oldDriverStored)
    {
        // Given a VARCHAR column and a parameter value without a text form
        // When the parameter is bound as a string and inserted
        // Then the new driver rejects the insert and the old driver stores the type name
        var expected = BehaviorDifference.NewDriverOnly("BD#text-parameter-rejects-value-without-text-form")
            ? Rejected
            : oldDriverStored;
        await AssertBindOutcomeAsync("VARCHAR", "VARCHAR", bindCase, expected, TestContext.Current.CancellationToken).ConfigureAwait(false);
    }
}
