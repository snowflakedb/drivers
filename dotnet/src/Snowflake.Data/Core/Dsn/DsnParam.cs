using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>A connection-string parameter the dotnet wrapper handles differently from plain pass-through.</summary>
/// <param name="Name">The parameter's name, kept for backward compatibility and matched case-insensitively.</param>
/// <param name="Forwarding">Whether the parameter is sent to sf_core.</param>
/// <param name="WriteHandlers">Run in order each time the parameter is written to or removed from the builder.</param>
/// <param name="Aliases">Other names the parameter is written under, matched case-insensitively, such as sf_core's own name for it.</param>
internal abstract record DsnParam(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers,
    IReadOnlyList<string> Aliases)
{
    /// <summary>Whether reading the parameter runs read handlers, which can supply a value when the caller set none.</summary>
    internal abstract bool HasReadHandlers { get; }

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
/// <see langword="null"/> means there is none; a value type always has one, except a nullable one such as <c>long?</c>,
/// where <see langword="null"/> also means there is none. A parameter with no default but with read handlers still runs
/// them when it is absent or empty, passing <see langword="null"/>; it has no value when they return <see langword="null"/>.
/// <see cref="DsnHandler"/> also sends it to
/// sf_core for a <see cref="DsnParamForwarding.Forwarded"/> parameter the caller did not set.
/// </param>
internal sealed record DsnParam<T>(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers,
    IReadOnlyList<IDsnParamReadHandler<T>> ReadHandlers,
    IReadOnlyList<IDsnParamValidator<T>> Validators,
    T? Default,
    IReadOnlyList<string> Aliases) : DsnParam(Name, Forwarding, WriteHandlers, Aliases)
{
    internal DsnParam(string Name) : this(Name, [])
    { }

    internal DsnParam(string Name, IReadOnlyList<string> Aliases)
        : this(Name, DsnParamForwarding.Forwarded, [], [], [], default, Aliases)
    { }

    internal override bool HasReadHandlers => ReadHandlers.Count > 0;

    /// <inheritdoc />
    internal override void Accept(IDsnParamVisitor visitor) => visitor.Visit(this);
}
