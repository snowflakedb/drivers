using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E.AuthBrowser;

[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class AuthBrowserCollection
{
    public const string Name = "AuthBrowser";
}

internal static class AuthBrowserEnvironment
{
    internal static string RequireParameter(string name)
    {
        var value = ParametersReader.Get(name);
        if (string.IsNullOrEmpty(value))
            throw new InvalidOperationException($"{name} is required in the auth-browser parameters");
        return value!;
    }
}
