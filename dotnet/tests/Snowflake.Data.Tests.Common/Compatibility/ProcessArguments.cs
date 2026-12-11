using System.Diagnostics;
#if NETFRAMEWORK
using System.Text;
#endif

namespace Snowflake.Data.Tests.Compatibility;

public static class ProcessArguments
{
#if NETFRAMEWORK
    public static void Add(ProcessStartInfo startInfo, IEnumerable<string> arguments) =>
        startInfo.Arguments = string.Join(" ", arguments.Select(Quote));

    private static string Quote(string argument)
    {
        var quoted = new StringBuilder("\"");
        var backslashes = 0;
        foreach (var character in argument)
        {
            if (character == '\\')
            {
                backslashes++;
                continue;
            }

            quoted.Append('\\', character == '"' ? (backslashes * 2) + 1 : backslashes);
            backslashes = 0;
            quoted.Append(character);
        }

        quoted.Append('\\', backslashes * 2);
        return quoted.Append('"').ToString();
    }
#else
    public static void Add(ProcessStartInfo startInfo, IEnumerable<string> arguments)
    {
        foreach (var argument in arguments)
            startInfo.ArgumentList.Add(argument);
    }
#endif
}
