using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Core.Dsn;

/// <summary>A connection-string parameter the dotnet wrapper handles differently from plain pass-through.</summary>
/// <param name="Name">The parameter's name, kept for backward compatibility and matched case-insensitively.</param>
/// <param name="Forwarding">Whether the parameter is sent to sf_core.</param>
/// <param name="WriteHandlers">Run in order each time the parameter is written to or removed from the builder.</param>
/// <param name="Aliases">
/// Other names the parameter is written under, matched case-insensitively. A parameter with <see cref="Core"/> has
/// none; it takes <see cref="CoreParam.AlternativeNames"/> instead.
/// </param>
internal abstract record DsnParam(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers,
    IReadOnlyList<string> Aliases)
{
    /// <summary>Whether reading the parameter runs read handlers, which can supply a value when the caller set none.</summary>
    internal abstract bool HasReadHandlers { get; }

    /// <summary>The sf_core parameter a <see cref="DsnParamForwarding.Forwarded"/> parameter is sent as.</summary>
    internal CoreParam? Core { get; init; }

    /// <summary>The names other than <see cref="Name"/> the parameter is written under.</summary>
    internal IReadOnlyList<string> OtherNames => Core?.AlternativeNames ?? Aliases;

    /// <summary>The type <see cref="DsnParser"/> reads the value as.</summary>
    internal abstract Type ReadType { get; }

    /// <summary>Creates a parameter sent to sf_core as <paramref name="core"/>, named and aliased as sf_core names it for the dotnet wrapper.</summary>
    /// <typeparam name="T">The type <see cref="DsnParser"/> reads the value as.</typeparam>
    internal static DsnParam<T> Forward<T>(CoreParam core) =>
        new(core.DotnetName, DsnParamForwarding.Forwarded, [], [], [], default, []) { Core = core };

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
/// <param name="Aliases">Other names the parameter is written under, matched case-insensitively.</param>
internal sealed record DsnParam<T>(
    string Name,
    DsnParamForwarding Forwarding,
    IReadOnlyList<IDsnParamWriteHandler> WriteHandlers,
    IReadOnlyList<IDsnParamReadHandler<T>> ReadHandlers,
    IReadOnlyList<IDsnParamValidator<T>> Validators,
    T? Default,
    IReadOnlyList<string> Aliases) : DsnParam(Name, Forwarding, WriteHandlers, Aliases)
{
    /// <inheritdoc />
    internal override Type ReadType => typeof(T);

    internal override bool HasReadHandlers => ReadHandlers.Count > 0;

    /// <inheritdoc />
    internal override void Accept(IDsnParamVisitor visitor) => visitor.Visit(this);
}
