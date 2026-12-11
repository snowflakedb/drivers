using Snowflake.Data.Core.Dsn;

namespace Snowflake.Data.Interfaces;

/// <summary>Adjusts or reports a <typeparamref name="T"/> value after it is read, for example by raising a timeout to a minimum.</summary>
/// <typeparam name="T">The type of the value read.</typeparam>
internal interface IDsnParamReadHandler<T>
{
    /// <summary>Returns the value to pass to the next handler, or to the reader after the last one.</summary>
    /// <remarks>Returning <see langword="null"/> from the last handler leaves the parameter with no value.</remarks>
    /// <param name="context">The parameter being read; <see cref="DsnParamContext.RawValue"/> is <see langword="null"/>.</param>
    /// <param name="store">The parameters being read, for a handler that depends on another parameter.</param>
    /// <param name="read">
    /// The value read so far; <see langword="null"/> when the parameter is absent or empty and has no default.
    /// </param>
    T OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, T read);
}
