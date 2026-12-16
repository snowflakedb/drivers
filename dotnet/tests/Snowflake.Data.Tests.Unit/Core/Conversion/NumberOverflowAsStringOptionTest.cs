using Microsoft.Extensions.Logging.Abstractions;
using Snowflake.Data.Core;
using Snowflake.Data.Core.DataConversion.ResultSetConversion;
using Snowflake.Data.Core.Dsn;
using Snowflake.Data.Core.Errors;
using Snowflake.Data.Proto;

namespace Snowflake.Data.Tests.Core.Conversion;

[Trait("Category", "Unit")]
public sealed class NumberOverflowAsStringOptionTest
{
    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;user=u")]
    [InlineData("account=a;ALLOW_NUMBER_OVERFLOW_AS_STRING=")]
    public void AbsentOrEmptyKeyIsOff(string connectionString) =>
        Assert.False(Load(connectionString).Read(DsnParamsRegistry.AllowNumberOverflowAsString));

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=true", true)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=TRUE", true)]
    [InlineData("allow_number_overflow_as_string=True", true)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING= true ", true)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=1", true)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=on", true)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=false", false)]
    [InlineData("Allow_Number_Overflow_As_String=FALSE", false)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=0", false)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=off", false)]
    public void ValueIsABooleanTokenInAnyCaseAndTheKeyIsCaseInsensitive(string connectionString, bool expected) =>
        Assert.Equal(expected, Load(connectionString).Read(DsnParamsRegistry.AllowNumberOverflowAsString));

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=yes")]
    [InlineData("ALLOW_NUMBER_OVERFLOW_AS_STRING=tru")]
    public void AnyOtherValueIsAnInvalidConnectionString(string connectionString)
    {
        var exception = Assert.Throws<SnowflakeDriverException>(
            () => Load(connectionString).Read(DsnParamsRegistry.AllowNumberOverflowAsString));

        Assert.Equal(SFError.INVALID_CONNECTION_STRING, exception.Error);
        Assert.Null(exception.QueryId);
        Assert.Null(exception.InnerException);
        Assert.Equal(["Invalid value of parameter ALLOW_NUMBER_OVERFLOW_AS_STRING."], exception.Args);
        Assert.Equal("Connection string is invalid: Invalid value of parameter ALLOW_NUMBER_OVERFLOW_AS_STRING.", exception.PublicMessage);
    }

    [SnowflakeTheory(RetriesCount = RetriesCount.NoRetries)]
    [InlineData("account=a;ALLOW_NUMBER_OVERFLOW_AS_STRING=true;user=u")]
    [InlineData("account=a;allow_number_overflow_as_string=true;user=u")]
    public void CoreOptionsKeepEveryOtherKeyAndLeaveTheKeyOutWhateverItsCase(string connectionString)
    {
        var options = DsnHandler.Instance.ToCoreOptions(Load(connectionString));

        Assert.DoesNotContain(options.Keys, key => key.Equals("ALLOW_NUMBER_OVERFLOW_AS_STRING", StringComparison.OrdinalIgnoreCase));
        Assert.Equal("a", options["account"].StringValue);
        Assert.Equal("u", options["user"].StringValue);
    }

    [SnowflakeFact(RetriesCount = RetriesCount.NoRetries)]
    public void ResolveCarriesTheOptionIntoTheConversionOptions()
    {
        var descriptor = new ResultSetDescriptor { QueryResultFormat = "arrow" };

        Assert.Equal(new ConversionOptions(false, ResultShape.Arrow, NumberOverflowAsString: false), ConversionOptions.Resolve(descriptor, numberOverflowAsString: false));
        Assert.Equal(new ConversionOptions(false, ResultShape.Arrow, NumberOverflowAsString: true), ConversionOptions.Resolve(descriptor, numberOverflowAsString: true));
    }

    private static DsnParamStore Load(string connectionString)
    {
        var store = new DsnParamStore(NullLogger.Instance);
        DsnHandler.Instance.Load(connectionString, store);
        return store;
    }
}
