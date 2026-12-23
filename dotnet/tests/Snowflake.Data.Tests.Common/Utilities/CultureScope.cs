using System.Globalization;

namespace Snowflake.Data.Tests.Utilities;

/// <summary>
/// Sets <see cref="CultureInfo.CurrentCulture"/> and restores the previous culture on dispose.
/// Declare it with <c>using var</c> so a test needs no try/finally for cleanup.
/// </summary>
public sealed class CultureScope : IDisposable
{
    private readonly CultureInfo _previous;

    private CultureScope(CultureInfo culture)
    {
        _previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = culture;
    }

    public static CultureScope Set(string culture) => new(CultureInfo.GetCultureInfo(culture));

    public void Dispose() => CultureInfo.CurrentCulture = _previous;
}
