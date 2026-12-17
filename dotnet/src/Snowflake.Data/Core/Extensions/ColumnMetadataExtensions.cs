using Snowflake.Data.Proto;

namespace Snowflake.Data.Core.Extensions;

internal static class ColumnMetadataExtensions
{
    internal static bool HasNestedFields(this ColumnMetadata column) => column.Fields.Count > 0;
}
