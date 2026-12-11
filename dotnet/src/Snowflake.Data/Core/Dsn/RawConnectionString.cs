using System.Data.Common;
using Snowflake.Data.Core.Errors;

namespace Snowflake.Data.Core.Dsn;

/// <summary>
/// Splits a connection string two ways, both kept for backward compatibility: with
/// <see cref="DbConnectionStringBuilder"/>, and again into raw values for the parameters that need them.
/// </summary>
internal static class RawConnectionString
{
    /// <summary>The keys of <paramref name="connectionString"/>, including keys whose value is empty.</summary>
    /// <remarks>
    /// <see cref="Parse"/> drops an unquoted empty value, so a key returned here may be missing from what it returns.
    /// </remarks>
    internal static IEnumerable<string> Keys(string connectionString) =>
        SplitPairs(connectionString).Where(tokens => tokens.Count >= 2).Select(tokens => tokens[0].Trim());

    /// <summary>Maps each key to its value as <see cref="DbConnectionStringBuilder"/> parses it.</summary>
    /// <remarks>
    /// The parser removes quotes and surrounding whitespace, and keeps the last value of a repeated key. Nothing is
    /// returned until the whole string has parsed.
    /// </remarks>
    /// <exception cref="SnowflakeDriverException">
    /// <see cref="SFError.INVALID_CONNECTION_STRING"/> when <paramref name="connectionString"/> is malformed.
    /// </exception>
    internal static IReadOnlyDictionary<string, string> Parse(string connectionString) =>
        GetKeys(connectionString).ToDictionary(pair => pair.Key, pair => pair.Value, StringComparer.OrdinalIgnoreCase);

    /// <summary>Maps each key to its value as written, splitting on <c>;</c> and then on <c>=</c>.</summary>
    /// <remarks>
    /// <para>
    /// Neither split happens inside a value that starts with <c>"</c> or <c>'</c>, after any whitespace, as in
    /// <see cref="Parse"/>; a doubled quote character inside it does not end it. A pair written inside another key's
    /// quoted value is therefore part of that value.
    /// </para>
    /// <para>
    /// Keys are trimmed, as in <see cref="Parse"/>. For backward compatibility, values are not trimmed. A key's raw value
    /// comes from its last pair, the one <see cref="Parse"/> keeps; when that pair does not split into exactly one key
    /// and one value, the key has no raw value.
    /// </para>
    /// <para>
    /// The two splits differ on some strings, for example on a key containing <c>==</c>, which <see cref="Parse"/> reads
    /// as an escaped <c>=</c>. A raw value is kept only when removing its whitespace and quotes gives the value
    /// <paramref name="parsed"/> holds for its key, so a pair that only this split sees cannot replace a parsed value.
    /// </para>
    /// </remarks>
    /// <param name="connectionString">The connection string to split.</param>
    /// <param name="parsed">The values <see cref="Parse"/> returned for <paramref name="connectionString"/>.</param>
    /// <param name="repeatedKeys">The keys, trimmed and matched case-insensitively, that more than one pair containing <c>=</c> names.</param>
    /// <returns>The raw values, keyed case-insensitively by the trimmed key.</returns>
    internal static Dictionary<string, string> Tokenize(
        string connectionString,
        IReadOnlyDictionary<string, string> parsed,
        out HashSet<string> repeatedKeys)
    {
        var rawValues = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var seenKeys = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        repeatedKeys = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var tokens in SplitPairs(connectionString))
        {
            if (tokens.Count < 2)
                continue;

            var key = tokens[0].Trim();
            if (!seenKeys.Add(key))
                repeatedKeys.Add(key);

            if (tokens.Count == 2 && parsed.TryGetValue(key, out var parsedValue) && Unquote(tokens[1]) == parsedValue)
                rawValues[key] = tokens[1];
            else
                rawValues.Remove(key);
        }

        return rawValues;
    }

    private static string Unquote(string rawValue)
    {
        var value = rawValue.Trim();
        if (value.Length < 2 || value[0] is not ('"' or '\'') || value[value.Length - 1] != value[0])
            return value;

        var quote = value[0].ToString();
        return value.Substring(1, value.Length - 2).Replace(quote + quote, quote);
    }

    private static IEnumerable<List<string>> SplitPairs(string connectionString)
    {
        var tokens = new List<string>();
        var tokenStart = 0;
        char? quote = null;
        var atValueStart = false;
        for (var i = 0; i < connectionString.Length; i++)
        {
            var character = connectionString[i];
            if (quote is { } open)
            {
                if (character != open)
                    continue;

                if (i + 1 < connectionString.Length && connectionString[i + 1] == open)
                    i++;
                else
                    quote = null;

                continue;
            }

            switch (character)
            {
                case ';':
                    tokens.Add(connectionString.Substring(tokenStart, i - tokenStart));
                    yield return tokens;
                    tokens = [];
                    tokenStart = i + 1;
                    atValueStart = false;
                    break;
                case '=':
                    tokens.Add(connectionString.Substring(tokenStart, i - tokenStart));
                    tokenStart = i + 1;
                    atValueStart = tokens.Count == 1;
                    break;
                case '"' or '\'' when atValueStart:
                    quote = character;
                    atValueStart = false;
                    break;
                default:
                    atValueStart &= char.IsWhiteSpace(character);
                    break;
            }
        }

        tokens.Add(connectionString.Substring(tokenStart));
        yield return tokens;
    }

    private static IEnumerable<(string Key, string Value)> GetKeys(string connectionString)
    {
        var parsed = new DbConnectionStringBuilder();
        try
        {
            parsed.ConnectionString = connectionString;
        }
        catch (ArgumentException exception)
        {
            throw new SnowflakeDriverException(SFError.INVALID_CONNECTION_STRING, null, exception, exception.Message);
        }

        foreach (var key in parsed.Keys)
        {
            if (key is not string keyString || parsed[keyString] is not string value)
                continue;

            yield return (keyString, value);
        }
    }
}
