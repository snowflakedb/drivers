using System.Numerics;
using Apache.Arrow;
using Apache.Arrow.Types;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Core;

/// <summary>
/// Arrow arrays, batches and descriptors in the shapes sf_core produces, for unit tests.
/// </summary>
internal static class UnitBatches
{
    internal static ColumnMetadata FixedColumn(string name = "C1", long scale = 0) =>
        new() { Name = name, Type = "fixed", Scale = scale, Precision = 38, Nullable = true };

    internal static ColumnMetadata TextColumn(string name = "C1") =>
        new() { Name = name, Type = "text", Nullable = true };

    internal static ColumnMetadata TimestampNtzColumn(string name = "C1", long scale = 9) =>
        new() { Name = name, Type = "timestamp_ntz", Scale = scale, Nullable = true };

    internal static ColumnMetadata TimestampLtzColumn(string name = "C1", long scale = 9) =>
        new() { Name = name, Type = "timestamp_ltz", Scale = scale, Nullable = true };

    internal static ColumnMetadata TimestampTzColumn(string name = "C1", long scale = 9) =>
        new() { Name = name, Type = "timestamp_tz", Scale = scale, Nullable = true };

    internal static ColumnMetadata TimeColumn(string name = "C1", long scale = 9) =>
        new() { Name = name, Type = "time", Scale = scale, Nullable = true };

    internal static ColumnMetadata DateColumn(string name = "C1") =>
        new() { Name = name, Type = "date", Nullable = true };

    internal static ColumnMetadata Column(string name, string type) =>
        new() { Name = name, Type = type, Nullable = true };

    internal static ResultSetDescriptor Descriptor(params ColumnMetadata[] columns)
    {
        var descriptor = new ResultSetDescriptor { QueryId = "01bf4a3e-0001-2c4f-0000-00a1b2c3d4e5" };
        descriptor.Columns.Add(columns);
        return descriptor;
    }

    internal static Int64Array Int64(params long?[] values)
    {
        var builder = new Int64Array.Builder();
        foreach (var value in values)
        {
            if (value is { } present)
                builder.Append(present);
            else
                builder.AppendNull();
        }

        return builder.Build();
    }

    /// <summary>
    /// A TIMESTAMP_NTZ or TIMESTAMP_LTZ array for scale 8 or 9: a struct of whole <c>epoch</c> seconds and
    /// <c>fraction</c> nanoseconds.
    /// </summary>
    internal static StructArray EpochFractions(params (long Epoch, int Fraction)?[] values)
    {
        var epochs = new Int64Array.Builder();
        var fractions = new Int32Array.Builder();
        var validity = new ArrowBuffer.BitmapBuilder();
        foreach (var value in values)
        {
            epochs.Append(value?.Epoch ?? 0);
            fractions.Append(value?.Fraction ?? 0);
            validity.Append(value is not null);
        }

        var type = new StructType(
        [
            new Field("epoch", Int64Type.Default, nullable: false),
            new Field("fraction", Int32Type.Default, nullable: false),
        ]);
        var nullCount = values.Count(value => value is null);
        return new StructArray(type, values.Length, [epochs.Build(), fractions.Build()], validity.Build(), nullCount);
    }

    /// <summary>
    /// A TIMESTAMP_TZ array for scale 0 to 3: a struct of <c>epoch</c> units of 10^-scale seconds and the
    /// <c>timezone</c> offset in minutes plus 1440.
    /// </summary>
    internal static StructArray TimestampTzUnits(params (long Units, int Timezone)?[] values)
    {
        var units = new Int64Array.Builder();
        var timezones = new Int32Array.Builder();
        var validity = new ArrowBuffer.BitmapBuilder();
        foreach (var value in values)
        {
            units.Append(value?.Units ?? 0);
            timezones.Append(value?.Timezone ?? 0);
            validity.Append(value is not null);
        }

        var type = new StructType(
        [
            new Field("epoch", Int64Type.Default, nullable: false),
            new Field("timezone", Int32Type.Default, nullable: false),
        ]);
        var nullCount = values.Count(value => value is null);
        return new StructArray(type, values.Length, [units.Build(), timezones.Build()], validity.Build(), nullCount);
    }

    /// <summary>
    /// A TIMESTAMP_TZ array for scale 4 to 9: a struct of whole <c>epoch</c> seconds, <c>fraction</c> nanoseconds
    /// and the <c>timezone</c> offset in minutes plus 1440.
    /// </summary>
    internal static StructArray TimestampTzEpochs(params (long Epoch, int Fraction, int Timezone)?[] values)
    {
        var epochs = new Int64Array.Builder();
        var fractions = new Int32Array.Builder();
        var timezones = new Int32Array.Builder();
        var validity = new ArrowBuffer.BitmapBuilder();
        foreach (var value in values)
        {
            epochs.Append(value?.Epoch ?? 0);
            fractions.Append(value?.Fraction ?? 0);
            timezones.Append(value?.Timezone ?? 0);
            validity.Append(value is not null);
        }

        var type = new StructType(
        [
            new Field("epoch", Int64Type.Default, nullable: false),
            new Field("fraction", Int32Type.Default, nullable: false),
            new Field("timezone", Int32Type.Default, nullable: false),
        ]);
        var nullCount = values.Count(value => value is null);
        var children = new IArrowArray[] { epochs.Build(), fractions.Build(), timezones.Build() };
        return new StructArray(type, values.Length, children, validity.Build(), nullCount);
    }

    /// <summary>A DATE array holding <paramref name="days"/> since 1 January 1970.</summary>
    internal static Date32Array Dates(params int?[] days)
    {
        var epoch = new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Unspecified);
        var builder = new Date32Array.Builder();
        foreach (var day in days)
        {
            if (day is { } present)
                builder.Append(epoch.AddDays(present));
            else
                builder.AppendNull();
        }

        return builder.Build();
    }

    internal static Int32Array Int32(params int?[] values)
    {
        var builder = new Int32Array.Builder();
        foreach (var value in values)
        {
            if (value is { } present)
                builder.Append(present);
            else
                builder.AppendNull();
        }

        return builder.Build();
    }

    internal static StringArray Strings(params string?[] values)
    {
        var builder = new StringArray.Builder();
        foreach (var value in values)
        {
            if (value is null)
                builder.AppendNull();
            else
                builder.Append(value);
        }

        return builder.Build();
    }

    internal static Decimal128Array Decimals(params decimal?[] values)
    {
        var builder = new Decimal128Array.Builder(new Decimal128Type(38, 0));
        foreach (var value in values)
        {
            if (value is { } present)
                builder.Append(present);
            else
                builder.AppendNull();
        }

        return builder.Build();
    }

    /// <summary>A NUMBER(38,0) array holding <paramref name="values"/>, which may lie outside the <see cref="decimal"/> range.</summary>
    internal static Decimal128Array Int128(params BigInteger[] values) => Int128AtScale(0, values);

    /// <summary>
    /// A NUMBER(38,<paramref name="scale"/>) array whose coefficients are <paramref name="values"/>, which may lie
    /// outside the <see cref="decimal"/> range.
    /// </summary>
    internal static Decimal128Array Int128AtScale(int scale, params BigInteger[] values)
    {
        var bytes = new byte[16 * values.Length];
        for (var i = 0; i < values.Length; i++)
        {
            var value = values[i].ToByteArray();
            var signExtension = values[i].Sign < 0 ? (byte)0xFF : (byte)0x00;
            for (var b = 0; b < 16; b++)
                bytes[(16 * i) + b] = b < value.Length ? value[b] : signExtension;
        }

        var data = new ArrayData(new Decimal128Type(38, scale), values.Length, 0, 0, [ArrowBuffer.Empty, new ArrowBuffer(bytes)]);
        return new Decimal128Array(data);
    }

    /// <summary>A VECTOR(INT) array: a fixed-size list of <paramref name="dimension"/> 32-bit integers per row.</summary>
    internal static FixedSizeListArray IntVectors(int dimension, params int[]?[] rows)
    {
        var values = new Int32Array.Builder();
        foreach (var row in rows)
            values.AppendRange(row ?? new int[dimension]);

        return Vectors(Int32Type.Default, dimension, rows, values.Build());
    }

    /// <summary>A VECTOR(FLOAT) array: a fixed-size list of <paramref name="dimension"/> floats per row.</summary>
    internal static FixedSizeListArray FloatVectors(int dimension, params float[]?[] rows)
    {
        var values = new FloatArray.Builder();
        foreach (var row in rows)
            values.AppendRange(row ?? new float[dimension]);

        return Vectors(FloatType.Default, dimension, rows, values.Build());
    }

    /// <summary>A batch whose columns are <paramref name="columns"/>, named C1, C2, ….</summary>
    internal static RecordBatch Batch(params IArrowArray[] columns)
    {
        var fields = columns.Select((column, i) => new Field($"C{i + 1}", column.Data.DataType, nullable: true));
        return new RecordBatch(new Schema(fields, null), columns, columns.Length == 0 ? 0 : columns[0].Length);
    }

    private static FixedSizeListArray Vectors(IArrowType elementType, int dimension, object?[] rows, IArrowArray values)
    {
        var validity = new ArrowBuffer.BitmapBuilder();
        foreach (var row in rows)
            validity.Append(row is not null);

        var type = new FixedSizeListType(new Field("item", elementType, nullable: false), dimension);
        return new FixedSizeListArray(type, rows.Length, values, validity.Build(), rows.Count(row => row is null));
    }
}
