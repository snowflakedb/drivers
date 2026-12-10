using System.Diagnostics;
using Snowflake.Data.Tests.Compatibility;

namespace Snowflake.Data.Tests.E2E.AuthBrowser;

internal static class NodeScript
{
    internal static Task RunAsync(string script, TimeSpan timeout, CancellationToken cancellationToken, params string[] arguments) =>
        CaptureAsync(script, timeout, new Dictionary<string, string>(), cancellationToken, arguments);

    internal static async Task<string> CaptureAsync(
        string script,
        TimeSpan timeout,
        IReadOnlyDictionary<string, string> environment,
        CancellationToken cancellationToken,
        params string[] arguments)
    {
        var result = await ExecuteAsync(script, timeout, arguments, environment, cancellationToken).ConfigureAwait(false);
        if (result.ExitCode != 0)
            throw new InvalidOperationException($"{script} failed (exit code {result.ExitCode}): {result.Output}");
        return result.Output;
    }

    private static async Task<(int ExitCode, string Output)> ExecuteAsync(
        string script,
        TimeSpan timeout,
        IEnumerable<string> arguments,
        IReadOnlyDictionary<string, string> environment,
        CancellationToken cancellationToken)
    {
        var startInfo = new ProcessStartInfo("node")
        {
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        ProcessArguments.Add(startInfo, new[] { script }.Concat(arguments));
        foreach (var variable in environment)
            startInfo.Environment[variable.Key] = variable.Value;

        using var process = Process.Start(startInfo)
            ?? throw new InvalidOperationException($"Could not start node for {script}");
        var stdout = process.StandardOutput.ReadToEndAsync();
        var stderr = process.StandardError.ReadToEndAsync();
        var exited = Task.Run(process.WaitForExit, cancellationToken);
        if (await Task.WhenAny(exited, Task.Delay(timeout, cancellationToken)).ConfigureAwait(false) != exited)
        {
            process.Kill();
            cancellationToken.ThrowIfCancellationRequested();
            throw new TimeoutException($"{script} did not finish within {timeout.TotalSeconds}s");
        }

        var output = (await stdout.ConfigureAwait(false)) + (await stderr.ConfigureAwait(false));
        return (process.ExitCode, output.Trim());
    }
}
