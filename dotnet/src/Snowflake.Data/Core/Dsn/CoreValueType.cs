namespace Snowflake.Data.Core.Dsn;

/// <summary>The type of value sf_core reads a parameter as.</summary>
internal enum CoreValueType
{
    /// <summary>Text.</summary>
    String,

    /// <summary>A 64-bit integer.</summary>
    Int,

    /// <summary>A floating-point number.</summary>
    Double,

    /// <summary>Binary data.</summary>
    Bytes,

    /// <summary><c>true</c> or <c>false</c>.</summary>
    Bool,
}
