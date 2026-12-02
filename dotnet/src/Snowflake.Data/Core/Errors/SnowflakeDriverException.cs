using Snowflake.Data.Core.Extensions;

namespace Snowflake.Data.Core.Errors;

/// <summary>A failure detected by the driver itself, identified by an <see cref="SFError"/>.</summary>
internal sealed class SnowflakeDriverException : SnowflakeException
{
    internal SnowflakeDriverException(SFError error, string? queryId, params object[] args)
        : this(error, queryId, null, args)
    {
    }

    internal SnowflakeDriverException(SFError error, string? queryId, Exception? innerException, params object[] args)
        : this(error, new ErrorTraits(ErrorClassification.Of(error)), queryId, innerException, args)
    {
    }

    internal SnowflakeDriverException(SFError error, ErrorTraits traits, string? queryId, Exception? innerException, params object[] args)
        : base(error.ToString(), queryId, innerException, traits)
    {
        Error = error;
        Args = args;
    }

    internal SFError Error { get; }

    /// <summary>Values formatted into the message of <see cref="Error"/>.</summary>
    internal object[] Args { get; }

    internal override string? SqlState => null;

    internal override int VendorCode => Error.GetErrorCode();

    internal override string PublicMessage => Error.FormatMessage(Args);
}
