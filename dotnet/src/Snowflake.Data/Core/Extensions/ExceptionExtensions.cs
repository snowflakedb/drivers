namespace Snowflake.Data.Core.Extensions;

internal static class ExceptionExtensions
{
    /// <summary>Whether <paramref name="exception"/> or any exception in its inner chain is a <typeparamref name="T"/>.</summary>
    internal static bool HasTypeInChain<T>(this Exception exception)
        where T : Exception
    {
        for (var current = exception; current is not null; current = current.InnerException)
        {
            if (current is T)
                return true;
        }

        return false;
    }
}
