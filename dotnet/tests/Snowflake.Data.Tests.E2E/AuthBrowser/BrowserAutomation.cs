using System.Net.Sockets;
using Snowflake.Data.Interfaces;

namespace Snowflake.Data.Tests.E2E.AuthBrowser;

internal static class BrowserAutomation
{
    private const string ProvideCredentialsScript = "/externalbrowser/provideBrowserCredentials.js";
    private const string CleanBrowserScript = "/externalbrowser/cleanBrowserProcesses.js";
    private const int ChromiumDebugPort = 9222;
    private static readonly TimeSpan s_browserLegTimeout = TimeSpan.FromSeconds(120);
    private static readonly TimeSpan s_openLegTimeout = TimeSpan.FromSeconds(90);

    /// <summary>
    /// Opens <paramref name="connection"/> while the container's Playwright script fills the
    /// identity provider login in headless Chromium. The open leg decides the outcome: its
    /// exception is rethrown even when the browser leg also failed. Chromium processes left by
    /// an earlier login are stopped before and after the run.
    /// </summary>
    internal static async Task OpenWithBrowserLoginAsync(
        ISnowflakeDbConnection connection,
        string scenario,
        string login,
        string password,
        string? totpSeed,
        CancellationToken cancellationToken)
    {
        await CleanBrowserProcessesAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            var open = Task.Run(() => connection.OpenAsync(cancellationToken), cancellationToken);
            var browser = Task.Run(() => RunBrowserLegAsync(scenario, login, password, totpSeed, cancellationToken), cancellationToken);

            var browserError = await AwaitQuietlyAsync(browser, s_browserLegTimeout, cancellationToken).ConfigureAwait(false);
            if (await Task.WhenAny(open, Task.Delay(s_openLegTimeout, cancellationToken)).ConfigureAwait(false) != open)
                throw new TimeoutException($"Open did not finish within {s_openLegTimeout.TotalSeconds}s of the browser leg");

            await open.ConfigureAwait(false);
            if (connection.State != ConnectionState.Open)
                throw new InvalidOperationException("Open finished without opening the connection", browserError);
        }
        finally
        {
            await CleanBrowserProcessesAsync(CancellationToken.None).ConfigureAwait(false);
        }
    }

    private static async Task CleanBrowserProcessesAsync(CancellationToken cancellationToken)
    {
        try
        {
            await NodeScript.RunAsync(CleanBrowserScript, TimeSpan.FromSeconds(30), cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception) when (exception is InvalidOperationException or TimeoutException)
        {
            // Cleanup is best effort; a leftover Chromium fails the next browser leg with its own error.
        }
    }

    private static async Task RunBrowserLegAsync(
        string scenario,
        string login,
        string password,
        string? totpSeed,
        CancellationToken cancellationToken)
    {
        await WaitForChromiumAsync(cancellationToken).ConfigureAwait(false);
        if (totpSeed is null)
            await NodeScript.RunAsync(ProvideCredentialsScript, TimeSpan.FromSeconds(60), cancellationToken, scenario, login, password).ConfigureAwait(false);
        else
            await NodeScript.RunAsync(ProvideCredentialsScript, TimeSpan.FromSeconds(90), cancellationToken, scenario, login, password, totpSeed).ConfigureAwait(false);
    }

    private static async Task WaitForChromiumAsync(CancellationToken cancellationToken)
    {
        var deadline = DateTime.UtcNow.AddSeconds(60);
        while (DateTime.UtcNow < deadline)
        {
            using var client = new TcpClient();
            try
            {
                await client.ConnectAsync("127.0.0.1", ChromiumDebugPort).ConfigureAwait(false);
                return;
            }
            catch (SocketException)
            {
                await Task.Delay(TimeSpan.FromSeconds(1), cancellationToken).ConfigureAwait(false);
            }
        }

        throw new TimeoutException($"Chromium did not open its debugging port {ChromiumDebugPort} within 60s");
    }

    private static async Task<Exception?> AwaitQuietlyAsync(Task task, TimeSpan timeout, CancellationToken cancellationToken)
    {
        if (await Task.WhenAny(task, Task.Delay(timeout, cancellationToken)).ConfigureAwait(false) != task)
            return new TimeoutException($"The browser leg did not finish within {timeout.TotalSeconds}s");

        try
        {
            await task.ConfigureAwait(false);
            return null;
        }
        catch (Exception exception) when (exception is InvalidOperationException or TimeoutException)
        {
            return exception;
        }
    }
}
