using Snowflake.Data.Core.Dsn;

namespace Snowflake.Data.Interfaces;

/// <summary>Rewrites the builder when a parameter is written to or removed from it.</summary>
/// <remarks>
/// Implementations are stateless and never throw: a value a handler cannot interpret is left as written, for a
/// validator to reject.
/// </remarks>
internal interface IDsnParamWriteHandler
{
    /// <summary>Applies the handler to <paramref name="store"/> after the parameter named <see cref="DsnParamContext.ParamName"/> changed.</summary>
    /// <param name="context">The parameter that changed. It may now be absent from <paramref name="store"/>.</param>
    /// <param name="store">The builder's parameters.</param>
    void OnWrite(DsnParamContext context, IDsnParamStore store);
}
