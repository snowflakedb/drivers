using System.Text.Json;

namespace Snowflake.Data.Tests.E2E;

/// <summary>
/// Compares a GeoJSON geometry by its <c>type</c> and <c>coordinates</c> members, ignoring layout and number
/// spelling, so the same assertion holds for every driver and result format.
/// </summary>
internal static class GeoJsonAssert
{
    /// <summary>
    /// <paramref name="geoJson"/> is a geometry of <paramref name="expectedType"/> whose coordinates equal
    /// <paramref name="expectedCoordinatesJson"/> to nine decimal places.
    /// </summary>
    internal static void Shape(string geoJson, string expectedType, string expectedCoordinatesJson)
    {
        using var document = JsonDocument.Parse(geoJson);
        var geometry = document.RootElement;
        Assert.Equal(expectedType, geometry.GetProperty("type").GetString());

        using var expected = JsonDocument.Parse(expectedCoordinatesJson);
        AssertCoordinatesEqual(expected.RootElement, geometry.GetProperty("coordinates"));
    }

    private static void AssertCoordinatesEqual(JsonElement expected, JsonElement actual)
    {
        Assert.Equal(expected.GetArrayLength(), actual.GetArrayLength());
        for (var i = 0; i < expected.GetArrayLength(); i++)
        {
            var expectedItem = expected[i];
            var actualItem = actual[i];
            if (expectedItem.ValueKind == JsonValueKind.Array)
            {
                Assert.Equal(JsonValueKind.Array, actualItem.ValueKind);
                AssertCoordinatesEqual(expectedItem, actualItem);
            }
            else
            {
                Assert.Equal(JsonValueKind.Number, actualItem.ValueKind);
                Assert.Equal(expectedItem.GetDouble(), actualItem.GetDouble(), 9);
            }
        }
    }
}
