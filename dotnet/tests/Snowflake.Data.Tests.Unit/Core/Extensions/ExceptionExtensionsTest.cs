using Snowflake.Data.Core.Extensions;

namespace Snowflake.Data.Tests.Core.Extensions;

[Trait("Category", "Unit")]
public sealed class ExceptionExtensionsTest
{
    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainIsTrueForTheExceptionItself()
    {
        Assert.True(new InvalidOperationException().HasTypeInChain<InvalidOperationException>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainIsTrueForDerivedType()
    {
        Assert.True(new TaskCanceledException().HasTypeInChain<OperationCanceledException>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainIsTrueForTypeDeepInInnerChain()
    {
        var exception = new Exception("outer", new ArgumentException("middle", new TimeoutException("inner")));

        Assert.True(exception.HasTypeInChain<TimeoutException>());
        Assert.True(exception.HasTypeInChain<ArgumentException>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainIsFalseWhenNoExceptionHasTheType()
    {
        var exception = new Exception("outer", new ArgumentException("inner"));

        Assert.False(exception.HasTypeInChain<TimeoutException>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainIsFalseForNoInnerExceptionAndOtherType()
    {
        Assert.False(new InvalidOperationException().HasTypeInChain<ArgumentException>());
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void HasTypeInChainDoesNotMatchBaseTypeOfTheRequestedType()
    {
        Assert.False(new Exception("plain").HasTypeInChain<InvalidOperationException>());
    }
}
