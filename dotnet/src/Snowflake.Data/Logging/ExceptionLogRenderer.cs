using System.Text;
using Snowflake.Data.Client;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Logging;

/// <summary>
/// Renders an exception chain for logging, naming each exception's type and showing the message only for exceptions
/// the driver defines.
/// </summary>
/// <remarks>
/// The order follows <see cref="Exception.ToString"/>: the chain reads from the outer exception to the innermost,
/// and the stack frames from the innermost exception to the outer one, each inner stack closed by the same
/// "End of inner exception stack trace" line.
/// </remarks>
internal static class ExceptionLogRenderer
{
    private const string InnerSeparator = " ---> ";
    private const string EndOfInnerStack = "   --- End of inner exception stack trace ---";

    internal static string Render(Exception exception, bool includeStack)
    {
        var text = new StringBuilder();
        AppendChain(text, exception);

        if (includeStack)
            AppendStacks(text, exception);

        return text.ToString();
    }

    internal static string RenderChain(Exception exception) => Render(exception, includeStack: false);

    internal static string? RenderStacks(Exception exception)
    {
        var text = new StringBuilder();
        AppendStacks(text, exception);
        return text.Length == 0 ? null : text.ToString().TrimStart();
    }

    internal static bool HasForeign(Exception exception) =>
        !IsAuthored(exception) || exception is SnowflakeException { CarriesRootCause: true } || Children(exception).Any(HasForeign);

    private static bool IsAuthored(Exception exception) =>
        exception is SnowflakeException or SnowflakeDbException;

    private static void AppendChain(StringBuilder text, Exception exception)
    {
        text.Append(exception.GetType().FullName);
        if (IsAuthored(exception))
            text.Append(": ").Append(exception is SnowflakeException carrier ? carrier.LogMessage : exception.Message);

        foreach (var child in Children(exception))
        {
            text.Append(InnerSeparator);
            AppendChain(text, child);
        }
    }

    private static void AppendStacks(StringBuilder text, Exception exception)
    {
        foreach (var child in Children(exception))
        {
            var start = text.Length;
            AppendStacks(text, child);
            if (text.Length > start)
                text.AppendLine().Append(EndOfInnerStack);
        }

        if (exception.StackTrace is { } stack)
            text.AppendLine().Append(stack);
    }

    private static IEnumerable<Exception> Children(Exception exception) => exception switch
    {
        AggregateException aggregate => aggregate.InnerExceptions,
        { InnerException: { } inner } => [inner],
        _ => [],
    };
}
