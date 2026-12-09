using System.Diagnostics.CodeAnalysis;
using System.Text.RegularExpressions;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn.Validators;

/// <summary>
/// Rejects an application name that does not start with a letter followed by 1 to 50 letters, digits, <c>.</c>,
/// <c>-</c> or <c>_</c>, with <see cref="SFError.INVALID_CONNECTION_PARAMETER_VALUE"/>.
/// </summary>
/// <remarks>
/// The default, the name of the running process, is not checked, so a process whose name breaks the rule still
/// connects.
/// </remarks>
internal sealed class ApplicationName : IDsnParamValidator<string>
{
    private static readonly Regex Format = new(@"^[A-Za-z]([A-Za-z0-9.\-_]){1,50}$", RegexOptions.CultureInvariant);

    private ApplicationName()
    {
    }

    /// <summary>The shared instance.</summary>
    internal static ApplicationName Instance { get; } = new();

    public bool TryValidate(DsnParamContext context, IReadOnlyDsnParamStore store, string read, [NotNullWhen(false)] out SnowflakeDriverException? error)
    {
        error = read == DsnParamsRegistry.Application.Default || Format.IsMatch(read)
            ? null
            : new SnowflakeDriverException(SFError.INVALID_CONNECTION_PARAMETER_VALUE, null, read, context.ParamName);
        return error is null;
    }

    public bool TryValidateEmpty(DsnParamContext context, IReadOnlyDsnParamStore store, ref SnowflakeDriverException? error) => true;
}
