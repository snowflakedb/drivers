using System.Reflection;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Tests.ArchitectureInvariantTests.Utils;

namespace Snowflake.Data.Tests.Unit.ArchitectureInvariantTests;

[Trait("Category", "Architecture")]
[Trait("Category", "Unit")]
public sealed class DsnParamsInvariantsTest
{
    [SnowflakeFact]
    public void DefaultTableHoldsEveryDeclaredParameter()
    {
        var declared = DeclaredParams();

        var violations = declared
            .Where(field => !DsnParamsRegistry.Instance.TryGet(field.Param.Name, out var registered) || !ReferenceEquals(registered, field.Param))
            .Select(field => $"{nameof(DsnParamsRegistry)}.{field.Name} ({field.Param.Name}) is not in {nameof(DsnParamsRegistry)}.{nameof(DsnParamsRegistry.Instance)}");

        Assert.NotEmpty(declared);
        AssertUtil.AssertOnViolations([], violations);
    }

    [SnowflakeFact]
    public void DefaultTableHoldsOnlyDeclaredParameters()
    {
        var declaredNames = DeclaredParams().Select(field => field.Param.Name).ToHashSet(StringComparer.OrdinalIgnoreCase);

        var violations = DsnParamsRegistry.Instance
            .Where(name => !declaredNames.Contains(name.Name))
            .Select(name => $"{name} is in {nameof(DsnParamsRegistry)}.{nameof(DsnParamsRegistry.Instance)} but has no static field on {nameof(DsnParamsRegistry)}");

        AssertUtil.AssertOnViolations([], violations);
    }

    private static List<(string Name, DsnParam Param)> DeclaredParams() =>
        typeof(DsnParamsRegistry)
            .GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .Where(field => typeof(DsnParam).IsAssignableFrom(field.FieldType))
            .Select(field => (field.Name, (DsnParam)field.GetValue(null)!))
            .ToList();
}
