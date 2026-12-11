using System.Reflection;
using Snowflake.Data.Configuration;
using Snowflake.Data.Tests.ArchitectureInvariantTests.Utils;

namespace Snowflake.Data.Tests.Unit.ArchitectureInvariantTests;

[Trait("Category", "Architecture")]
[Trait("Category", "Unit")]
public sealed class EnvVarsInvariantsTest
{
    [SnowflakeFact]
    public void EveryEnvironmentVariableNameIsDeclaredOnce()
    {
        var names = DeclaredNames();

        var violations = names
            .GroupBy(name => name, StringComparer.OrdinalIgnoreCase)
            .Where(group => group.Count() > 1)
            .Select(group => $"{group.Key} is declared {group.Count()} times on {nameof(EnvVars)}");

        Assert.NotEmpty(names);
        AssertUtil.AssertOnViolations([], violations);
    }

    private static List<string> DeclaredNames() =>
        typeof(EnvVars)
            .GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .Where(field => field.FieldType.IsGenericType && field.FieldType.GetGenericTypeDefinition() == typeof(EnvVar<>))
            .Select(field => (string)field.FieldType.GetProperty(nameof(EnvVar<int>.Name))!.GetValue(field.GetValue(null))!)
            .ToList();
}
