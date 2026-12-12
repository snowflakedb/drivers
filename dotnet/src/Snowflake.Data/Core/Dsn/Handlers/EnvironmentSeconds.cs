using Snowflake.Data.Configuration;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Handlers;

/// <summary>Sends the integer value of an environment variable, in seconds, when the connection string does not set the parameter.</summary>
internal sealed class EnvironmentSeconds : IDsnParamReadHandler<long?>
{
    private readonly EnvVar<int?> _envVar;
    private readonly IEnvironmentFacade _environment;

    internal EnvironmentSeconds(EnvVar<int?> envVar, IEnvironmentFacade environment)
    {
        _envVar = envVar;
        _environment = environment;
    }

    /// <summary>The environment variable this handler reads.</summary>
    internal EnvVar<int?> EnvVar => _envVar;

    public long? OnRead(DsnParamContext context, IReadOnlyDsnParamStore store, long? read) =>
        read ?? _environment.GetNullableInt(_envVar);
}
