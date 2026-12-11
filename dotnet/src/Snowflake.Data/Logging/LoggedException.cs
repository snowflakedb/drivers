namespace Snowflake.Data.Logging;

/// <summary>
/// The exception a host logger receives in place of one whose chain holds an exception the driver does not define.
/// </summary>
/// <remarks>
/// <see cref="Message"/> and <see cref="ToString"/> carry the <see cref="ExceptionLogRenderer"/> text, which starts
/// with the logged exception's type name; a foreign exception contributes only its type name.
/// <see cref="StackTrace"/> is the stack frames when the event's level shows them, and <see langword="null"/>
/// otherwise.
/// </remarks>
internal sealed class LoggedException : Exception
{
    private readonly string? _stackTrace;

    internal LoggedException(Exception original, bool includeStack)
        : base(ExceptionLogRenderer.RenderChain(original))
    {
        _stackTrace = includeStack ? ExceptionLogRenderer.RenderStacks(original) : null;
    }

    public override string? StackTrace => _stackTrace;

    public override string ToString() =>
        _stackTrace is null ? Message : Message + Environment.NewLine + _stackTrace;
}
