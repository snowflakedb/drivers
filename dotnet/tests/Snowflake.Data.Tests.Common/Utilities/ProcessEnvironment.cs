using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.Utilities;

public static class ProcessEnvironment
{
    public static void Set(string name, string? value)
    {
        Environment.SetEnvironmentVariable(name, value);
        NativeEnvironment.Set(name, value);
    }

    public static IDisposable Override(string name, string? value)
    {
        var previous = Environment.GetEnvironmentVariable(name);
        Set(name, value);
        return new Restore(name, previous);
    }

    private sealed class Restore : IDisposable
    {
        private readonly string _name;
        private readonly string? _previous;

        public Restore(string name, string? previous)
        {
            _name = name;
            _previous = previous;
        }

        public void Dispose() => Set(_name, _previous);
    }
}
