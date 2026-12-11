using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>A connection-string parameter the dotnet wrapper handles differently from plain pass-through.</summary>
/// <param name="Name">The parameter's name, kept for backward compatibility and matched case-insensitively.</param>
/// <param name="Forwarding">Whether the parameter is sent to sf_core.</param>
/// <param name="WriteHandlers">Run in order each time the parameter is written to or removed from the builder.</param>
internal abstract record DsnParam(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers)
{
    /// <summary>Passes this parameter to <paramref name="visitor"/> with the type of its value.</summary>
    internal abstract void Accept(IDsnParamVisitor visitor);
}

/// <summary>A connection-string parameter whose value the wrapper reads as <typeparamref name="T"/>.</summary>
/// <typeparam name="T">The type <see cref="DsnParser"/> reads the value as.</typeparam>
/// <param name="Name">The parameter's name, kept for backward compatibility and matched case-insensitively.</param>
/// <param name="Forwarding">Whether the parameter is sent to sf_core.</param>
/// <param name="WriteHandlers">Run in order each time the parameter is written to or removed from the builder.</param>
/// <param name="ReadHandlers">Run in order each time the parameter is read with <see cref="IReadOnlyDsnParamStore.Read{T}"/>.</param>
/// <param name="Validators">Check the parsed value after the read handlers.</param>
/// <param name="Default">
/// The value used when the caller did not set the parameter or set it to an empty value. For a reference type,
/// <see langword="null"/> means there is none; a value type always has one. <see cref="DsnHandler"/> also sends it to
/// sf_core for a <see cref="DsnParamForwarding.Forwarded"/> parameter the caller did not set.
/// </param>
internal sealed record DsnParam<T>(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers,
    IReadOnlyList<IDsnParamReadHandler<T>> ReadHandlers,
    IReadOnlyList<IDsnParamValidator<T>> Validators,
    T? Default) : DsnParam(Name, Forwarding, WriteHandlers)
{
    /// <inheritdoc />
    internal override void Accept(IDsnParamVisitor visitor) => visitor.Visit(this);
}
