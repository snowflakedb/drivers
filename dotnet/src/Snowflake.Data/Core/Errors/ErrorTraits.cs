namespace Snowflake.Data.Core.Errors;

/// <summary>What a carrier reports about its failure besides its message, codes and query ID.</summary>
/// <param name="Category">The kind of failure, which selects the public exception type.</param>
/// <param name="IsTransient">Whether retrying the operation that failed may succeed without any other change.</param>
/// <param name="ReauthenticationRequired">Whether the session cannot be renewed, so the caller has to open a new connection.</param>
internal readonly record struct ErrorTraits(ErrorCategory Category, bool IsTransient = false, bool ReauthenticationRequired = false);
