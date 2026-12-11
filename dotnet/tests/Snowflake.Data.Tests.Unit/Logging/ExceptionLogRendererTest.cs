using System.Runtime.CompilerServices;
using Snowflake.Data.Client;
using Snowflake.Data.Core;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Logging;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Logging;

[Trait("Category", "Unit")]
[Trait("Category", "Logging")]
public sealed class ExceptionLogRendererTest
{
    private const string EndOfInnerStack = "--- End of inner exception stack trace ---";

    private static readonly Dictionary<string, Func<Exception>> ChainsByName = new()
    {
        ["authored"] = () => Authored(),
        ["foreign"] = () => new InvalidOperationException("foreign"),
        ["authored with foreign inner"] = () => Authored(new TimeoutException("inner")),
        ["authored with authored inner"] = () => Authored(Authored()),
        ["foreign two levels deep"] = () => Authored(Authored(new TimeoutException("deep"))),
        ["aggregate of authored"] = () => new AggregateException(Authored(), Authored()),
        ["aggregate with a foreign item"] = () => new AggregateException(Authored(), new TimeoutException("item")),
    };

    public static TheoryData<string, bool> Chains => new()
    {
        { "authored", false },
        { "foreign", true },
        { "authored with foreign inner", true },
        { "authored with authored inner", false },
        { "foreign two levels deep", true },
        { "aggregate of authored", true },
        { "aggregate with a foreign item", true },
    };

    [SnowflakeFact]
    public void RenderOmitsTheRootCauseOfAServerErrorAndHasForeignFlagsIt()
    {
        var carrier = SnowflakeException.FromCore(new ServiceException(new DriverException
        {
            Message = "SQL execution internal error",
            VendorCode = 300002,
            RootCause = "https://account.snowflake.com/stage?token=abc123",
        }));

        var rendered = ExceptionLogRenderer.Render(carrier, includeStack: false);

        Assert.Equal($"{typeof(SnowflakeServerException).FullName}: SQL execution internal error", rendered);
        Assert.True(ExceptionLogRenderer.HasForeign(carrier));
    }

    [SnowflakeFact]
    public void RenderShowsOnlyTheErrorNameOfADriverErrorCarryingCoreText()
    {
        var carrier = SnowflakeException.FromCore(new ServiceException(new DriverException
        {
            Message = "Failed to release the handle",
            RootCause = "https://account.snowflake.com/stage?token=abc123",
        }));

        var rendered = ExceptionLogRenderer.Render(carrier, includeStack: false);

        Assert.Equal($"{typeof(SnowflakeDriverException).FullName}: {SFError.INTERNAL_ERROR}", rendered);
        Assert.False(ExceptionLogRenderer.HasForeign(carrier));
    }

    [SnowflakeTheory]
    [MemberData(nameof(Chains))]
    public void HasForeignChecksEveryExceptionInTheChain(string chain, bool expected)
    {
        Assert.Equal(expected, ExceptionLogRenderer.HasForeign(ChainsByName[chain]()));
    }

    [SnowflakeFact]
    public void ChainReadsOuterFirstAndStacksReadInnermostFirst()
    {
        var exception = ThrowWrapped();

        var rendered = ExceptionLogRenderer.Render(exception, includeStack: true);

        Assert.StartsWith(
            $"{typeof(SnowflakeServerException).FullName}: outer ---> {typeof(TimeoutException).FullName}",
            rendered,
            StringComparison.Ordinal);
        var innerFrame = rendered.IndexOf(nameof(ThrowInner), StringComparison.Ordinal);
        var separator = rendered.IndexOf(EndOfInnerStack, StringComparison.Ordinal);
        var outerFrame = rendered.LastIndexOf(nameof(ThrowWrapped), StringComparison.Ordinal);
        Assert.True(innerFrame >= 0 && innerFrame < separator && separator < outerFrame, rendered);
    }

    [SnowflakeFact]
    public void ExceptionsWithoutStacksAddNoSeparator()
    {
        var rendered = ExceptionLogRenderer.Render(Authored(new TimeoutException("inner")), includeStack: true);

        Assert.DoesNotContain(EndOfInnerStack, rendered, StringComparison.Ordinal);
        Assert.Null(ExceptionLogRenderer.RenderStacks(Authored(new TimeoutException("inner"))));
    }

    private static SnowflakeServerException Authored(Exception? inner = null) =>
        new("42000", 1003, "outer", null, inner);

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static Exception ThrowWrapped()
    {
        try
        {
            try
            {
                ThrowInner();
            }
            catch (TimeoutException inner)
            {
                throw Authored(inner);
            }
        }
        catch (Exception outer)
        {
            return outer;
        }

        throw new InvalidOperationException("unreachable");
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void ThrowInner() => throw new TimeoutException("inner");
}
