using System.Text.RegularExpressions;
using Snowflake.Data.Interfaces;
using Snowflake.Data.Tests.Compatibility;
using Snowflake.Data.Tests.Utilities;

namespace Snowflake.Data.Tests.E2E.AuthBrowser;

/// <summary>
/// TOTP passcodes for the shared MFA pool user. Snowflake rejects a second passcode from a 30s
/// window that was already used, and locks the user (394512) after repeated failures, so every
/// window is claimed once through a marker file and a lockout stops the remaining MFA tests.
/// </summary>
internal static class TotpCodes
{
    private const string TotpGeneratorScript = "/externalbrowser/totpGenerator.js";
    private const int StepSeconds = 30;
    private const int MinValiditySeconds = 8;
    private const int MaxWindows = 3;
    private const int MfaLockoutCode = 394512;

    internal static async Task<ISnowflakeDbConnection> OpenWithTotpRetryAsync(
        ITestOutputHelper output,
        string seed,
        Func<string, string> connectionStringForPasscode,
        CancellationToken cancellationToken)
    {
        Skip.When(IsSharedMfaExhausted(), "The shared MFA user already exhausted its TOTP retries in this run");
        Exception? lastError = null;
        var submits = 0;
        var advances = 0;

        while (submits < MaxWindows)
        {
            var minted = await FreshCodeAsync(seed, cancellationToken).ConfigureAwait(false);
            if (minted is null)
            {
                if (advances++ >= MaxWindows)
                    break;
                await SleepToNextWindowAsync(cancellationToken).ConfigureAwait(false);
                continue;
            }

            submits++;
            var connection = AuthenticationTestSupport.CreateConnection(output, connectionStringForPasscode(minted.Value.Code));
            var opened = false;
            try
            {
                await connection.OpenAsync(cancellationToken).ConfigureAwait(false);
                opened = true;
                return connection;
            }
            catch (Exception exception) when (DriverErrors.IsDriverError(exception))
            {
                lastError = exception;
                if (IsMfaLockout(exception))
                {
                    MarkSharedMfaExhausted();
                    Skip.When(true, "The shared MFA user is locked (394512); skipping this and later MFA tests");
                }

                if (!IsRetryableTotpError(exception))
                    throw;
                output.WriteLine($"[mfa-helper] TOTP submit {submits} failed; retrying with a fresh window");
                if (TotpWindowId() == minted.Value.WindowId)
                    await SleepToNextWindowAsync(cancellationToken).ConfigureAwait(false);
            }
            finally
            {
                if (!opened)
                    connection.Dispose();
            }
        }

        if (submits == 0)
            throw new InvalidOperationException($"Could not mint a TOTP for an unused window after {MaxWindows} windows");
        MarkSharedMfaExhausted();
        throw new InvalidOperationException($"Failed to connect after {submits} TOTP submits", lastError);
    }

    private static bool IsRetryableTotpError(Exception exception) =>
        exception.Message.IndexOf("TOTP Invalid", StringComparison.Ordinal) >= 0
        || exception.Message.IndexOf("invalid passcode", StringComparison.OrdinalIgnoreCase) >= 0;

    private static bool IsMfaLockout(Exception exception) =>
        DriverErrors.HasVendorCode(exception, MfaLockoutCode)
        || exception.Message.IndexOf("394512", StringComparison.Ordinal) >= 0
        || exception.Message.IndexOf("too many failed mfa", StringComparison.OrdinalIgnoreCase) >= 0;

    private static async Task<(string Code, long WindowId)?> FreshCodeAsync(string seed, CancellationToken cancellationToken)
    {
        var code = await CurrentCodeAsync(seed, cancellationToken).ConfigureAwait(false);
        var windowId = TotpWindowId();
        return ClaimWindow(windowId) ? (code, windowId) : null;
    }

    private static async Task<string> CurrentCodeAsync(string seed, CancellationToken cancellationToken)
    {
        var remaining = StepSeconds - (DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() / 1000.0 % StepSeconds);
        if (remaining < MinValiditySeconds)
            await Task.Delay(TimeSpan.FromSeconds(remaining + 1), cancellationToken).ConfigureAwait(false);

        var output = await NodeScript.CaptureAsync(
            TotpGeneratorScript,
            TimeSpan.FromSeconds(40),
            new Dictionary<string, string> { ["SNOWFLAKE_AUTH_MFA_SEED"] = seed },
            cancellationToken).ConfigureAwait(false);
        var codes = Regex.Matches(output, @"\b\d{6}\b").Cast<Match>().Select(match => match.Value).ToList();
        return codes.Count switch
        {
            1 => codes[0],
            2 or 3 => codes[codes.Count - 2],
            _ => throw new InvalidOperationException($"totpGenerator.js printed {codes.Count} six-digit codes; expected 1, 2 or 3"),
        };
    }

    private static long TotpWindowId() => DateTimeOffset.UtcNow.ToUnixTimeSeconds() / StepSeconds;

    private static async Task SleepToNextWindowAsync(CancellationToken cancellationToken)
    {
        var wait = StepSeconds - (DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() / 1000.0 % StepSeconds);
        await Task.Delay(TimeSpan.FromSeconds(wait + 1), cancellationToken).ConfigureAwait(false);
    }

    private static bool ClaimWindow(long windowId)
    {
        Directory.CreateDirectory(StateDirectory());
        try
        {
            using var marker = new FileStream(
                Path.Combine(StateDirectory(), $"ud-mfa-used-totp-window-{windowId}"),
                FileMode.CreateNew,
                FileAccess.Write);
            return true;
        }
        catch (IOException) when (File.Exists(Path.Combine(StateDirectory(), $"ud-mfa-used-totp-window-{windowId}")))
        {
            return false;
        }
    }

    private static bool IsSharedMfaExhausted() => File.Exists(ExhaustedFlagPath());

    private static void MarkSharedMfaExhausted()
    {
        Directory.CreateDirectory(StateDirectory());
        File.WriteAllText(ExhaustedFlagPath(), "1\n");
    }

    private static string ExhaustedFlagPath() => Path.Combine(StateDirectory(), "ud-mfa-connect-exhausted");

    private static string StateDirectory()
    {
        var root = new[] { "WORKSPACE_ROOT", "WORKSPACE" }
            .Select(Environment.GetEnvironmentVariable)
            .FirstOrDefault(value => !string.IsNullOrEmpty(value)) ?? Path.GetTempPath();
        var tag = Environment.GetEnvironmentVariable("BUILD_TAG");
        return Path.Combine(root, ".ud-mfa-totp-state", string.IsNullOrEmpty(tag) ? "local" : tag);
    }
}
