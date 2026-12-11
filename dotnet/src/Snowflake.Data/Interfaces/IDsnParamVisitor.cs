using Snowflake.Data.Core.Dsn;

namespace Snowflake.Data.Interfaces;

/// <summary>Receives each parameter of a <see cref="DsnParamsRegistry"/> table with the type of its value.</summary>
internal interface IDsnParamVisitor
{
    /// <summary>Called once for <paramref name="param"/>.</summary>
    void Visit<T>(DsnParam<T> param);
}
